; rustling-tulip per-user installer (NSIS 3, Modern UI 2).
;
; Installs the three release binaries and the phone app's built files, a Start
; menu shortcut, an optional desktop shortcut and the optional daemon autostart
; entry, puts its folder on the user PATH, then registers itself in HKCU's
; uninstall list. No elevation: everything lives under $LOCALAPPDATA and HKCU.
;
; Built by `.\rt.ps1 installer`, which passes VERSION, NUMVERSION, BINDIR and
; OUTFILE; see tools/installer/README.md.

Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!ifndef VERSION
  !error "VERSION is not defined: pass /DVERSION=<x.y.z[-suffix]>."
!endif
!ifndef NUMVERSION
  !error "NUMVERSION is not defined: pass /DNUMVERSION=<x.y.z>."
!endif
!ifndef BINDIR
  !error "BINDIR is not defined: pass /DBINDIR=<path to target\release>."
!endif
!ifndef OUTFILE
  !error "OUTFILE is not defined: pass /DOUTFILE=<path to the setup exe>."
!endif

!define APPEXE "rustling-tulip-native.exe"
!define DAEMONEXE "rustling-tulipd.exe"
!define TRACEREXE "rt-tracer.exe"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\rustling-tulip"
!define RUNKEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define RUNVALUE "rustling-tulip-daemon"
; The client's toast activator class, which the client registers itself at
; startup (with its Start-menu shortcut): ACTIVATOR_CLSID in
; apps/native/src/toast_activation.rs.
!define TOASTCLSIDKEY "Software\Classes\CLSID\{354BE9DC-6D82-4269-8883-D13CE3E38648}"

Name "rustling-tulip"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\rustling-tulip"
InstallDirRegKey HKCU "${UNINSTKEY}" "InstallLocation"

VIProductVersion "${NUMVERSION}.0"
VIAddVersionKey "ProductName" "rustling-tulip"
VIAddVersionKey "FileVersion" "${NUMVERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "CompanyName" "leftos"
VIAddVersionKey "FileDescription" "rustling-tulip installer"
; NSIS warns (9100, an error under /WX) when the standard key is missing.
VIAddVersionKey "LegalCopyright" "leftos. MIT License."

!define MUI_ICON "${__FILEDIR__}\icon.ico"
!define MUI_UNICON "${__FILEDIR__}\icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APPEXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Run rustling-tulip"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

; Stops a running daemon before the uninstaller deletes the files, with the
; installed daemon's own `shutdown`: it sends the token only to a listener
; that proves it holds it, and leaves every rt-tracer.exe alive. The running
; daemon is a cached copy, so the installed exe is never locked. Its exit
; code is only logged: a missing or unproven daemon must not fail the
; uninstall. An install stops the daemon through `apply-update` instead.
!macro RT_STOP_DAEMON
  Push $0
  IfFileExists "$INSTDIR\${DAEMONEXE}" 0 rt_stop_done
  nsExec::ExecToLog '"$INSTDIR\${DAEMONEXE}" shutdown'
  Pop $0
  DetailPrint "rustling-tulipd shutdown exited with $0"
rt_stop_done:
  Pop $0
!macroend

; Adds the install folder to, or removes it from, the user PATH
; (HKCU\Environment, value Path) with the installed user-path.ps1, because an
; SSH client runs `rustling-tulipd bridge` on this host by name and Windows
; sshd starts it with the user's PATH from the registry. PowerShell, not NSIS
; strings, edits the value: an NSIS string holds 1024 characters, and a user
; PATH can be longer. The script prints its own outcome, which ExecToLog puts
; in the details; a failure is logged and the setup carries on.
;
; A folder ending in `\` (a drive root such as D:\) gets that backslash
; doubled: the command-line parser reads `\"` as a literal quote, so "D:\"
; would arrive as D:", while "D:\\" arrives as D:\.
; user-path.tests.ps1 mirrors this quoting; keep the two in step.
!macro RT_USER_PATH ACTION DIR
  Push $0
  Push $1
  StrCpy $1 "${DIR}"
  StrCpy $0 $1 "" -1
  ${If} $0 == "\"
    StrCpy $1 "$1\"
  ${EndIf}
  nsExec::ExecToLog '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$INSTDIR\user-path.ps1" -${ACTION} -Dir "$1"'
  Pop $0
  ${If} $0 != 0
    DetailPrint "The user PATH was not changed: user-path.ps1 -${ACTION} exited with $0."
  ${EndIf}
  Pop $1
  Pop $0
!macroend

; Drops one trailing `\` from VAR, so "X" and "X\" compare equal. Uses $2.
!macro RT_TRIM_TRAILING_BACKSLASH VAR
  StrCpy $2 ${VAR} "" -1
  ${If} $2 == "\"
    StrCpy ${VAR} ${VAR} -1
  ${EndIf}
!macroend

; The install folder of the previous install, read before this one rewrites it.
Var PreviousInstDir
; The previous install's DisplayVersion, empty on a first install.
Var OldVersion
; 1 when the command line holds /UPDATE: the files are applied, and of the
; registry only DisplayVersion is written, once they are in place.
Var UpdateMode
; 1 when the command line holds /RELAUNCH, or once RtAskClientToQuit has asked
; a running client to quit: `apply-update` starts the client again when it
; ends, whatever its outcome, unless a client already runs.
Var RelaunchMode
; 1 when the command line holds /RESTARTDAEMON: `apply-update` starts the
; installed daemon again when it ends, unless it relaunches the client.
Var RestartDaemonMode
; The installer mutex's handle. The install thread owns the mutex from before
; it clears the staging folder until the sections end, when Windows releases
; it; the next installer waiting on it then gets it as abandoned.
Var InstallerMutex
; 1 once `apply-update` has run, whatever its exit code: it has then written
; last-result.json and started what /RELAUNCH or /RESTARTDAEMON asks for.
Var ApplyUpdateRan
; The line .onInstFailed records in last-result.json when an /UPDATE run ends
; before `apply-update` ran; set before each point where the run can fail.
Var FailMessage
; The quit-for-update event's handle while this run holds the event set, else
; empty.
Var QuitEvent
; 1 when the run aborted because the installer mutex was not held in time: its
; record then never replaces a last-result.json another run wrote.
Var LockTimedOut

Function .onInit
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/UPDATE" $R1
  ${IfNot} ${Errors}
    StrCpy $UpdateMode 1
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "/RELAUNCH" $R1
  ${IfNot} ${Errors}
    StrCpy $RelaunchMode 1
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "/RESTARTDAEMON" $R1
  ${IfNot} ${Errors}
    StrCpy $RestartDaemonMode 1
  ${EndIf}
  ClearErrors
FunctionEnd

; Puts what is staged in $INSTDIR\.staging in place with the staged daemon's
; own `apply-update` (crates/daemon/src/cli_apply_update.rs): it takes the
; update mutex, waits for the client to exit, stops the running daemon before
; writing anything, refuses while anything still runs from $INSTDIR, swaps
; each file in with the client last and the staged `pwa` folder whole, rolls
; every swap back on a failure, writes last-result.json and, under /RELAUNCH or
; /RESTARTDAEMON, starts the client or the installed daemon again.
; Leaves its exit code in $0 ("error" when it could not be started) and its
; output in $1, sets $ApplyUpdateRan to 1 when it ran, then removes the
; staging folder, which the installer mutex makes this run's own.
;
; A --to folder ending in `\` (a drive root) gets that backslash doubled, as
; in RT_USER_PATH, so it never forms `\"` with the closing quote.
Function RtApplyUpdate
  StrCpy $3 $INSTDIR
  StrCpy $2 $3 "" -1
  ${If} $2 == "\"
    StrCpy $3 "$3\"
  ${EndIf}
  StrCpy $2 '"$INSTDIR\.staging\${DAEMONEXE}" apply-update --from "$INSTDIR\.staging" --to "$3"'
  ${If} $OldVersion != ""
    StrCpy $2 '$2 --old-version "$OldVersion"'
  ${EndIf}
  ${If} $UpdateMode == 1
    StrCpy $2 "$2 --update"
  ${EndIf}
  ${If} $RelaunchMode == 1
    StrCpy $2 "$2 --relaunch"
  ${EndIf}
  ${If} $RestartDaemonMode == 1
    StrCpy $2 "$2 --restart-daemon"
  ${EndIf}
  nsExec::ExecToStack $2
  Pop $0
  Pop $1
  ${If} $0 != "error"
    StrCpy $ApplyUpdateRan 1
  ${EndIf}
  DetailPrint "rustling-tulipd apply-update exited with $0: $1"
  RMDir /r "$INSTDIR\.staging"
FunctionEnd

; Asks a running client of this build to quit, so `apply-update`'s wait for
; the client sees it go: the client creates the manual-reset event
; Local\rustling-tulip-quit-for-update (QUIT_FOR_UPDATE_EVENT in
; crates/update-core/src/lib.rs) and quits as Restart to update does, keeping
; the daemon and its sessions running, when it sees the event set after it saw
; it clear. No event means no such client runs, and the run carries on. A
; client asked to quit is one `apply-update` brings back: the run passes
; --relaunch, whatever its command line held.
Function RtAskClientToQuit
  Push $0
  System::Call 'kernel32::OpenEventW(i 0x0002, i 0, w "Local\rustling-tulip-quit-for-update") p .r0'
  ${If} $0 <> 0
    StrCpy $QuitEvent $0
    System::Call 'kernel32::SetEvent(p $QuitEvent)'
    StrCpy $RelaunchMode 1
    DetailPrint "Asked the running rustling-tulip client to quit"
  ${EndIf}
  Pop $0
FunctionEnd

; Clears the quit-for-update event and closes it, when this run holds it, so a
; client started from now on stays.
Function RtReleaseQuitEvent
  ${If} $QuitEvent != ""
    System::Call 'kernel32::ResetEvent(p $QuitEvent)'
    System::Call 'kernel32::CloseHandle(p $QuitEvent)'
    StrCpy $QuitEvent ""
  ${EndIf}
FunctionEnd

; Writes $FailMessage to last-result.json in the updates folder, in the shape
; `apply-update` writes (LastResult in crates/update-core/src/lib.rs): the
; folder is RUSTLING_TULIP_UPDATES_DIR when set, else the client's own. The
; record goes to a .tmp file first and is renamed over the old one, except
; after a lock timeout, whose record is written only when none exists: the run
; holding the lock, or the `apply-update` that refused, may have written one.
Function RtWriteAbortRecord
  Push $0
  Push $2
  ReadEnvStr $0 RUSTLING_TULIP_UPDATES_DIR
  ${If} $0 == ""
    StrCpy $0 "$LOCALAPPDATA\leftos\rustling-tulip\data\updates"
  ${EndIf}
  CreateDirectory $0
  ClearErrors
  ${If} $LockTimedOut == 1
  ${AndIf} ${FileExists} "$0\last-result.json"
    DetailPrint "Kept the last-result.json already in $0"
  ${Else}
    Call RtWriteAbortRecordTo
  ${EndIf}
  Pop $2
  Pop $0
FunctionEnd

; Writes the abort record into the updates folder $0, using $2 for the file.
Function RtWriteAbortRecordTo
  ClearErrors
  FileOpen $2 "$0\last-result.json.tmp" w
  ${If} ${Errors}
    DetailPrint "Could not write $0\last-result.json.tmp"
  ${Else}
    ${If} $OldVersion == ""
      FileWrite $2 '{"from":null,"message":"$FailMessage","ok":false,"to":"${VERSION}"}'
    ${Else}
      FileWrite $2 '{"from":"$OldVersion","message":"$FailMessage","ok":false,"to":"${VERSION}"}'
    ${EndIf}
    FileClose $2
    Delete "$0\last-result.json"
    Rename "$0\last-result.json.tmp" "$0\last-result.json"
  ${EndIf}
FunctionEnd

; Starts the installed client, telling it which version it replaced, as
; `apply-update`'s relaunch does, unless a client of this build already runs:
; every such client holds the quit-for-update event open.
Function RtRelaunchClient
  Push $0
  System::Call 'kernel32::OpenEventW(i 0x00100000, i 0, w "Local\rustling-tulip-quit-for-update") p .r0'
  ${If} $0 <> 0
    System::Call 'kernel32::CloseHandle(p r0)'
    DetailPrint "A rustling-tulip client is already running; not starting another"
  ${ElseIf} ${FileExists} "$INSTDIR\${APPEXE}"
    ${If} $OldVersion != ""
      Exec '"$INSTDIR\${APPEXE}" --updated-from "$OldVersion"'
    ${Else}
      Exec '"$INSTDIR\${APPEXE}"'
    ${EndIf}
  ${EndIf}
  Pop $0
FunctionEnd

; A failed install (a file not unpacked, the installer mutex not taken in
; time, `apply-update` not started or failing) clears the quit-for-update
; event. A run that ends before `apply-update` ran then stands in for its
; outcome: under /UPDATE it records $FailMessage in last-result.json for the
; client to show (it writes no host-update-result.json), and under /RELAUNCH,
; or after it asked a client to quit, it starts the installed client.
Function .onInstFailed
  Call RtReleaseQuitEvent
  ${If} $ApplyUpdateRan != 1
    ${If} $UpdateMode == 1
      Call RtWriteAbortRecord
    ${EndIf}
    ${If} $RelaunchMode == 1
      Call RtRelaunchClient
    ${EndIf}
  ${EndIf}
FunctionEnd

; A reinstall pointed at another folder takes the previous folder off the user
; PATH, so sshd never runs the stale exe left there and uninstalling the new
; folder leaves no entry behind.
Function RtRemovePreviousInstDirFromPath
  Push $0
  Push $1
  Push $2
  StrCpy $0 $PreviousInstDir
  StrCpy $1 $INSTDIR
  !insertmacro RT_TRIM_TRAILING_BACKSLASH $0
  !insertmacro RT_TRIM_TRAILING_BACKSLASH $1
  ${If} $PreviousInstDir != ""
  ${AndIf} $0 != $1
    !insertmacro RT_USER_PATH Remove $PreviousInstDir
  ${EndIf}
  Pop $2
  Pop $1
  Pop $0
FunctionEnd

Section "rustling-tulip" SEC_APP
  SectionIn RO
  ; One installer at a time from here until its `apply-update` returns
  ; (Local\rustling-tulip-installer, INSTALLER_MUTEX in
  ; crates/update-core/src/lib.rs), so the staging folder below is this run's
  ; alone. It is not the update mutex, which `apply-update` takes itself. A
  ; mutex not held within five minutes aborts the run before staging.
  StrCpy $FailMessage "another rustling-tulip setup is still running; this one was not applied"
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "Local\rustling-tulip-installer") p .r0'
  StrCpy $InstallerMutex $0
  System::Call 'kernel32::WaitForSingleObject(p $InstallerMutex, i 0) i .r0'
  ${If} $0 = 258
    DetailPrint "Waiting for another rustling-tulip setup to finish"
    System::Call 'kernel32::WaitForSingleObject(p $InstallerMutex, i 300000) i .r0'
  ${EndIf}
  ${If} $0 <> 0
  ${AndIf} $0 <> 128
    ; Only for the record and the relaunch's --updated-from.
    ReadRegStr $OldVersion HKCU "${UNINSTKEY}" "DisplayVersion"
    StrCpy $LockTimedOut 1
    MessageBox MB_OK|MB_ICONSTOP "Another rustling-tulip setup is still running; this one was not applied." /SD IDOK
    Abort
  ${EndIf}
  ; Read under the lock, so an install that finished meanwhile is the one seen.
  ClearErrors
  ReadRegStr $PreviousInstDir HKCU "${UNINSTKEY}" "InstallLocation"
  ClearErrors
  ReadRegStr $OldVersion HKCU "${UNINSTKEY}" "DisplayVersion"
  ClearErrors
  ; Everything goes to the staging folder; only `apply-update` writes $INSTDIR.
  ; A file that cannot be written is skipped with the error flag set (the
  ; write prompt's Ignore, which a silent run picks), and the check after the
  ; last one aborts the run.
  StrCpy $FailMessage "the installer could not unpack the update; nothing was changed"
  RMDir /r "$INSTDIR\.staging"
  ClearErrors
  SetOutPath "$INSTDIR\.staging"
  File "${BINDIR}\${DAEMONEXE}"
  File "${BINDIR}\${TRACEREXE}"
  File "${BINDIR}\${APPEXE}"
  File "${__FILEDIR__}\user-path.ps1"
  ; The phone app the daemon serves over the tailnet. Its contents go straight
  ; into `.staging\pwa`, leaving the staged folder for `apply-update` to move
  ; whole; a missing or empty folder fails the build here (`/WX`) rather than
  ; shipping a daemon that answers 503.
  SetOutPath "$INSTDIR\.staging\pwa"
  File /r "${BINDIR}\pwa\*.*"
  SetOutPath "$INSTDIR\.staging"
  WriteUninstaller "$INSTDIR\.staging\uninstall.exe"
  ${If} ${Errors}
    SetOutPath "$INSTDIR"
    RMDir /r "$INSTDIR\.staging"
    MessageBox MB_OK|MB_ICONSTOP "Setup could not unpack the update; nothing was changed." /SD IDOK
    SetErrorLevel 2
    Abort
  ${EndIf}
  SetOutPath "$INSTDIR"
  StrCpy $FailMessage "the installer could not start apply-update; nothing was changed"
  Call RtAskClientToQuit
  Call RtApplyUpdate
  Call RtReleaseQuitEvent
  ${If} $0 != 0
    ${If} $1 == ""
      StrCpy $1 "Setup could not update the app (code $0)."
    ${Else}
      StrCpy $1 "Setup could not update the app (code $0):$\r$\n$\r$\n$1"
    ${EndIf}
    ${If} $0 == "error"
      StrCpy $0 1
    ${EndIf}
    MessageBox MB_OK|MB_ICONSTOP $1 /SD IDOK
    SetErrorLevel $0
    Abort
  ${EndIf}

  ; An update leaves the Run value, the shortcuts, the PATH and the rest of
  ; the uninstall key as the user's install set them.
  ${If} $UpdateMode == 1
    WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
    Return
  ${EndIf}

  CreateShortcut "$SMPROGRAMS\rustling-tulip.lnk" "$INSTDIR\${APPEXE}"

  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "rustling-tulip"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "leftos"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" "$INSTDIR\${APPEXE}"
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1

  Call RtRemovePreviousInstDirFromPath
  !insertmacro RT_USER_PATH Add $INSTDIR
SectionEnd

Section "Start the daemon when I sign in" SEC_AUTOSTART
  ${If} $UpdateMode != 1
    WriteRegStr HKCU "${RUNKEY}" "${RUNVALUE}" '"$INSTDIR\${DAEMONEXE}" --detach'
  ${EndIf}
SectionEnd

Section /o "Desktop shortcut" SEC_DESKTOP
  ${If} $UpdateMode != 1
    CreateShortcut "$DESKTOP\rustling-tulip.lnk" "$INSTDIR\${APPEXE}"
  ${EndIf}
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_APP} "The rustling-tulip client, the daemon it talks to and the tracer that keeps terminal sessions alive."
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_AUTOSTART} "Start the daemon in the background when you sign in, so the client connects at once."
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_DESKTOP} "Put a rustling-tulip shortcut on the desktop."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  !insertmacro RT_STOP_DAEMON

  ; The scheduled task `rustling-tulipd bridge` registers to start the daemon
  ; in this user's logon (crates/daemon-client/src/logon_task.rs, `task_name`:
  ; \leftos\rustling-tulip\daemon-<user SID>). `$$` passes a literal `$` to
  ; PowerShell.
  Push $0
  nsExec::ExecToLog `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value; Unregister-ScheduledTask -TaskPath '\leftos\rustling-tulip\' -TaskName ('daemon-' + $$sid) -Confirm:$$false -ErrorAction SilentlyContinue"`
  Pop $0
  DetailPrint "deleting the daemon's scheduled task exited with $0"
  Pop $0

  DeleteRegValue HKCU "${RUNKEY}" "${RUNVALUE}"
  DeleteRegKey HKCU "${TOASTCLSIDKEY}"
  !insertmacro RT_USER_PATH Remove $INSTDIR

  Delete "$INSTDIR\${APPEXE}"
  Delete "$INSTDIR\${DAEMONEXE}"
  Delete "$INSTDIR\${TRACEREXE}"
  Delete "$INSTDIR\user-path.ps1"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$INSTDIR\*.old"
  Delete "$INSTDIR\*.new"
  RMDir /r "$INSTDIR\pwa"
  RMDir /r "$INSTDIR\pwa.old"
  RMDir /r "$INSTDIR\pwa.new"
  RMDir /r "$INSTDIR\.staging"

  Delete "$SMPROGRAMS\rustling-tulip.lnk"
  Delete "$DESKTOP\rustling-tulip.lnk"

  DeleteRegKey HKCU "${UNINSTKEY}"
  RMDir "$INSTDIR"
SectionEnd
