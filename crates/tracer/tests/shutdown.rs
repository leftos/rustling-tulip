//! The tracer exits promptly after `TracerRequest::Stop`, even when a
//! grandchild still holds the child's console open.
//!
//! The child is `cmd.exe`, which starts a long-lived background process on
//! the same console before printing a marker and running a long foreground
//! `ping`. `Stop` terminates the job object, ending `cmd.exe` and the
//! background process, so a tracer that still closes the pseudoconsole on
//! shutdown never waits on the grandchild.

#![cfg(windows)]

use std::os::windows::io::AsRawHandle as _;
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use interprocess::local_socket::tokio::Stream;
use interprocess::local_socket::tokio::prelude::*;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tracer_protocol::{
    InboundTracerResponse, SUPPORTED_TRACER_VERSIONS, TRACER_VERSION, TracerHello, TracerRequest,
    TracerResponse,
};
use widestring::U16CStr;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree, WAIT_OBJECT_0};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
    LABEL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, TOKEN_INFORMATION_CLASS,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_USER, TokenIntegrityLevel, TokenUser,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::core::PWSTR;

/// Same flag the daemon spawns the tracer with, so the tracer has no console
/// of its own.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// The hang guard of every wait in this test: the socket, the ready marker,
/// the exit after Stop and the cleanup. A passing run never reaches it, so a
/// busy machine only makes the run slower; reaching it means a hang.
const HANG_GUARD: Duration = Duration::from_secs(120);
const READY_MARKER: &str = "RT_TRACER_READY";
/// `ConPTY`'s startup cursor-position query, which the tracer answers and
/// removes.
const CURSOR_QUERY: &str = "\x1b[6n";
/// The file the no-daemon child creates, in its working directory.
const STARTED_FILE: &str = "started.marker";
const CDB_PATH: &str = r"C:\Program Files (x86)\Windows Kits\10\Debuggers\x64\cdb.exe";
/// How long the stack capture of an already hung tracer may run; it only
/// shapes the failure report.
const CDB_TIMEOUT: Duration = Duration::from_secs(30);

/// Kills the tracer when the test ends, so a failing run leaves no stray
/// process behind. Its kill-on-close job object takes the child tree with it.
struct TracerProcess(Child);

impl Drop for TracerProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{}-{nanos}", std::process::id())
}

/// The names one test's tracer goes by, and its own directory.
struct Case {
    session_id: String,
    pipe_name: String,
    dir: PathBuf,
}

impl Case {
    fn new() -> anyhow::Result<Self> {
        let suffix = unique_suffix();
        let session_id = format!("shutdown-test-{suffix}");
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(&session_id);
        std::fs::create_dir_all(&dir).context("creating test dir")?;
        Ok(Self {
            session_id,
            pipe_name: format!("rt-tracer-test-{suffix}"),
            dir,
        })
    }

    /// Starts the tracer with `script` as its child's `cmd.exe /c` command
    /// line.
    fn spawn_tracer(&self, script: &str) -> anyhow::Result<TracerProcess> {
        spawn_tracer(&self.session_id, &self.pipe_name, &self.dir, script)
    }
}

fn spawn_tracer(
    session_id: &str,
    pipe_name: &str,
    dir: &Path,
    script: &str,
) -> anyhow::Result<TracerProcess> {
    let child = Command::new(env!("CARGO_BIN_EXE_rt-tracer"))
        .arg("--session-id")
        .arg(session_id)
        .arg("--pipe-name")
        .arg(pipe_name)
        .arg("--cwd")
        .arg(dir)
        .arg("cmd.exe")
        .arg("/c")
        .arg(script)
        .env("RUSTLING_TULIP_TRACER_LOG", dir.join("tracer.log"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .context("spawning rt-tracer")?;
    Ok(TracerProcess(child))
}

async fn connect(pipe_name: &str) -> anyhow::Result<Stream> {
    let started = Instant::now();
    loop {
        let name = pipe_name.to_ns_name::<GenericNamespaced>()?;
        match Stream::connect(name).await {
            Ok(stream) => return Ok(stream),
            Err(err) if started.elapsed() >= HANG_GUARD => {
                return Err(err).context(format!(
                    "hung: the tracer socket was not connectable within {HANG_GUARD:?}"
                ));
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

async fn write_line<W, T>(writer: &mut W, msg: &T) -> anyhow::Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
    T: serde::Serialize,
{
    let mut line = serde_json::to_string(msg)?;
    line.push('\n');
    writer.write_all(line.as_bytes()).await?;
    Ok(())
}

/// Read Output frames until the child has printed [`READY_MARKER`], failing at
/// once on the frame that shows [`CURSOR_QUERY`]. Sends nothing, so the child
/// starts only if the tracer answered the query itself.
async fn read_to_ready<R>(reader: &mut R) -> anyhow::Result<()>
where
    R: tokio::io::AsyncBufRead + Unpin,
{
    let mut output = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 {
            bail!("tracer closed the socket before the child was ready; output {output:?}");
        }
        if let InboundTracerResponse::Known(TracerResponse::Output { data_b64 }) =
            InboundTracerResponse::from_json_str(line.trim_end())?
        {
            output.push_str(&String::from_utf8_lossy(&B64.decode(data_b64)?));
            ensure!(
                !output.contains(CURSOR_QUERY),
                "the startup query reached the daemon: {output:?}"
            );
            if output.contains(READY_MARKER) {
                return Ok(());
            }
        }
    }
}

/// Connects to the tracer and completes the handshake.
async fn attach(
    pipe_name: &str,
) -> anyhow::Result<(
    BufReader<tokio::io::ReadHalf<Stream>>,
    tokio::io::WriteHalf<Stream>,
)> {
    let stream = connect(pipe_name).await?;
    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);

    let hello = TracerHello {
        version: TRACER_VERSION,
        supported: SUPPORTED_TRACER_VERSIONS.to_vec(),
    };
    write_line(&mut write_half, &hello).await?;
    let mut welcome = String::new();
    ensure!(
        reader.read_line(&mut welcome).await? > 0,
        "tracer closed the socket before Welcome"
    );
    Ok((reader, write_half))
}

/// Waits for the child to create `path`, failing at once if the tracer exits.
async fn wait_for_file(path: &Path, tracer: &mut TracerProcess) -> anyhow::Result<()> {
    let started = Instant::now();
    while !path.exists() {
        if let Some(status) = tracer.0.try_wait()? {
            bail!(
                "the tracer exited ({status}) before {} appeared",
                path.display()
            );
        }
        ensure!(
            started.elapsed() < HANG_GUARD,
            "hung: {} did not appear within {HANG_GUARD:?}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok(())
}

async fn wait_for_exit(tracer: &mut TracerProcess) -> anyhow::Result<Option<i32>> {
    let started = Instant::now();
    while started.elapsed() < HANG_GUARD {
        if let Some(status) = tracer.0.try_wait()? {
            return Ok(Some(status.code().unwrap_or(-1)));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(None)
}

/// Waits for the child to create `path` holding a decimal pid, failing at
/// once if the tracer exits.
async fn wait_for_pid(path: &Path, tracer: &mut TracerProcess) -> anyhow::Result<u32> {
    let started = Instant::now();
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && let Ok(pid) = text.trim().parse::<u32>()
        {
            return Ok(pid);
        }
        if let Some(status) = tracer.0.try_wait()? {
            bail!(
                "the tracer exited ({status}) before {} held a pid",
                path.display()
            );
        }
        ensure!(
            started.elapsed() < HANG_GUARD,
            "hung: {} did not hold a pid within {HANG_GUARD:?}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Opens `pid` with wait rights; the handle closes when dropped.
fn open_for_wait(pid: u32) -> anyhow::Result<OwnedHandle> {
    // SAFETY: OpenProcess returns a new handle owned by this test, which
    // OwnedHandle closes.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }
        .with_context(|| format!("opening process {pid} for wait"))?;
    Ok(OwnedHandle(handle))
}

/// Waits for `handle` to be signalled, up to the hang guard.
fn wait_signalled(handle: HANDLE, what: &str) -> anyhow::Result<()> {
    let timeout_ms = u32::try_from(HANG_GUARD.as_millis())?;
    // SAFETY: `handle` is a live process handle opened with SYNCHRONIZE.
    let wait = unsafe { WaitForSingleObject(handle, timeout_ms) };
    ensure!(
        wait.0 == WAIT_OBJECT_0.0,
        "hung: {what} was not signalled within {HANG_GUARD:?} (wait {:#x})",
        wait.0
    );
    Ok(())
}

#[tokio::test]
async fn stop_ends_the_grandchild_and_the_tracer_exits() -> anyhow::Result<()> {
    let case = Case::new()?;
    std::fs::write(
        case.dir.join("grandchild.ps1"),
        "Set-Content -Path grandchild.pid -Value $PID -Encoding ascii\nStart-Sleep -Seconds 600\n",
    )?;
    let script = format!(
        "start /b powershell -NoProfile -ExecutionPolicy Bypass -File grandchild.ps1 & echo {READY_MARKER} & ping -n 600 127.0.0.1 >nul"
    );
    let mut tracer = case.spawn_tracer(&script)?;
    let (mut reader, mut write_half) = attach(&case.pipe_name).await?;

    tokio::time::timeout(HANG_GUARD, read_to_ready(&mut reader))
        .await
        .context(format!(
            "hung: the child printed no ready marker within {HANG_GUARD:?}"
        ))??;

    let grandchild_pid = wait_for_pid(&case.dir.join("grandchild.pid"), &mut tracer).await?;
    let grandchild = open_for_wait(grandchild_pid)?;

    write_line(&mut write_half, &TracerRequest::Stop).await?;

    wait_signalled(grandchild.0, "the grandchild")?;

    let exited = wait_for_exit(&mut tracer).await?;
    if exited.is_none() {
        let stacks = capture_stacks(&tracer, &case.dir).await;
        bail!(
            "hung: the tracer did not exit within {HANG_GUARD:?} after Stop (log: {}, {stacks})",
            case.dir.join("tracer.log").display()
        );
    }
    let log = std::fs::read_to_string(case.dir.join("tracer.log"))?;
    ensure!(
        log.contains("supervisor: stop terminated the job"),
        "the tracer log has no stop-terminated-the-job line: {log}"
    );
    drop(tracer);
    remove_test_dir(&case.dir).await
}

#[tokio::test]
async fn a_child_exiting_by_itself_leaves_the_tracer_exit_to_end_the_grandchild()
-> anyhow::Result<()> {
    let case = Case::new()?;
    std::fs::write(
        case.dir.join("grandchild.ps1"),
        "Set-Content -Path grandchild.pid -Value $PID -Encoding ascii\nStart-Sleep -Seconds 600\n",
    )?;
    let script = format!(
        "start /b powershell -NoProfile -ExecutionPolicy Bypass -File grandchild.ps1 & echo {READY_MARKER} & set /p go="
    );
    let mut tracer = case.spawn_tracer(&script)?;
    let (mut reader, mut write_half) = attach(&case.pipe_name).await?;

    tokio::time::timeout(HANG_GUARD, read_to_ready(&mut reader))
        .await
        .context(format!(
            "hung: the child printed no ready marker within {HANG_GUARD:?}"
        ))??;

    let grandchild_pid = wait_for_pid(&case.dir.join("grandchild.pid"), &mut tracer).await?;
    let grandchild = open_for_wait(grandchild_pid)?;

    // The child waits for a line, so it exits only once the handle is open.
    let enter = TracerRequest::Input {
        data_b64: B64.encode("\r"),
    };
    write_line(&mut write_half, &enter).await?;

    let exited = wait_for_exit(&mut tracer).await?;
    if exited.is_none() {
        let stacks = capture_stacks(&tracer, &case.dir).await;
        bail!(
            "hung: the tracer did not exit within {HANG_GUARD:?} after its child exited (log: {}, {stacks})",
            case.dir.join("tracer.log").display()
        );
    }
    wait_signalled(grandchild.0, "the grandchild")?;
    drop(tracer);
    remove_test_dir(&case.dir).await
}

#[tokio::test]
async fn the_startup_query_never_reaches_the_daemon() -> anyhow::Result<()> {
    let case = Case::new()?;
    let script = format!("echo {READY_MARKER} & ping -n 600 127.0.0.1 >nul");
    let tracer = case.spawn_tracer(&script)?;
    let (mut reader, _write_half) = attach(&case.pipe_name).await?;

    tokio::time::timeout(HANG_GUARD, read_to_ready(&mut reader))
        .await
        .context(format!(
            "hung: the child printed no ready marker within {HANG_GUARD:?}"
        ))??;

    drop(tracer);
    remove_test_dir(&case.dir).await
}

#[tokio::test]
async fn a_session_starts_with_no_daemon_attached() -> anyhow::Result<()> {
    let case = Case::new()?;
    let script =
        format!("echo {READY_MARKER} & type nul > {STARTED_FILE} & ping -n 600 127.0.0.1 >nul");
    let mut tracer = case.spawn_tracer(&script)?;

    wait_for_file(&case.dir.join(STARTED_FILE), &mut tracer).await?;

    let (mut reader, _write_half) = attach(&case.pipe_name).await?;
    tokio::time::timeout(HANG_GUARD, read_to_ready(&mut reader))
        .await
        .context(format!(
            "hung: the replay showed no ready marker within {HANG_GUARD:?}"
        ))??;

    drop(tracer);
    remove_test_dir(&case.dir).await
}

#[tokio::test]
async fn a_tracer_whose_pipe_is_taken_exits_non_zero() -> anyhow::Result<()> {
    let case = Case::new()?;
    let name = case.pipe_name.as_str().to_ns_name::<GenericNamespaced>()?;
    let _squatter = ListenerOptions::new()
        .name(name)
        .create_tokio()
        .context("taking the tracer's pipe name first")?;
    let mut tracer = case.spawn_tracer("ping -n 600 127.0.0.1 >nul")?;

    let exited = wait_for_exit(&mut tracer).await?;
    let Some(code) = exited else {
        bail!(
            "hung: the tracer whose pipe is taken did not exit within {HANG_GUARD:?} (log: {})",
            case.dir.join("tracer.log").display()
        );
    };
    ensure!(
        code != 0,
        "the tracer whose pipe is taken exited with code 0"
    );

    drop(tracer);
    remove_test_dir(&case.dir).await
}

/// A handle closed when dropped.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by this module and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// A string a Win32 call allocated with `LocalAlloc`, freed when dropped.
struct LocalString(PWSTR);

impl Drop for LocalString {
    fn drop(&mut self) {
        // SAFETY: the string was allocated by the conversion that filled it
        // and is freed once, here.
        unsafe { LocalFree(Some(HLOCAL(self.0.0.cast()))) };
    }
}

/// The token information `class` as `u64` words, aligned for the structures
/// the call returns. `what` names the information in a failure.
fn token_information(
    token: HANDLE,
    class: TOKEN_INFORMATION_CLASS,
    what: &str,
) -> anyhow::Result<Vec<u64>> {
    let mut needed = 0u32;
    // SAFETY: a size query with no buffer; it fails with
    // ERROR_INSUFFICIENT_BUFFER and sets `needed`.
    let _ = unsafe { GetTokenInformation(token, class, None, 0, &raw mut needed) };
    ensure!(needed > 0, "the token reported no {what} information");
    let mut buffer = vec![0u64; usize::try_from(needed)?.div_ceil(8)];
    // SAFETY: `buffer` holds at least `needed` bytes and outlives the call.
    unsafe {
        GetTokenInformation(
            token,
            class,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &raw mut needed,
        )
    }
    .with_context(|| format!("reading the token's {what} information"))?;
    Ok(buffer)
}

/// This process's user SID and whether its token is at High integrity or
/// above, read the way the tracer reads its own token.
fn own_token_sid_and_elevation() -> anyhow::Result<(String, bool)> {
    let mut token = HANDLE::default();
    // SAFETY: the current process's pseudo-handle needs no closing; `token`
    // receives a handle closed by `OwnedHandle`.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) }
        .context("opening this test process's token")?;
    let token = OwnedHandle(token);

    let user = token_information(token.0, TokenUser, "user")?;
    // SAFETY: the call filled `user` with a TOKEN_USER whose SID points into
    // the same buffer, which is alive and aligned.
    let sid = unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut wide = PWSTR::null();
    // SAFETY: `sid` is the valid user SID read above; `wide` receives a
    // LocalAlloc'd string freed below.
    unsafe { ConvertSidToStringSidW(sid, &raw mut wide) }.context("converting the user SID")?;
    let wide = LocalString(wide);
    // SAFETY: `wide` is the NUL-terminated string the conversion allocated,
    // alive until `wide` drops.
    let sid_text = unsafe { U16CStr::from_ptr_str(wide.0.0.cast_const()) }.to_string()?;

    let label = token_information(token.0, TokenIntegrityLevel, "integrity label")?;
    // SAFETY: as for the user SID, with a TOKEN_MANDATORY_LABEL.
    let sid = unsafe { (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid };
    // SAFETY: `sid` is the valid label SID read above.
    let count = unsafe { *GetSidSubAuthorityCount(sid) };
    ensure!(count > 0, "the integrity label has no sub-authority");
    // SAFETY: `count - 1` is below the SID's sub-authority count.
    let rid = unsafe { *GetSidSubAuthority(sid, u32::from(count - 1)) };
    Ok((sid_text, rid >= 0x3000))
}

/// Opens the tracer's pipe, retrying until it exists and the tracer accepts.
async fn open_pipe(pipe_name: &str) -> anyhow::Result<NamedPipeClient> {
    let started = Instant::now();
    // `interprocess` prepends `\\.\pipe\` to a namespaced name; the raw
    // `ClientOptions` wants the whole path.
    let path = format!(r"\\.\pipe\{pipe_name}");
    loop {
        match ClientOptions::new().open(&path) {
            Ok(client) => return Ok(client),
            Err(err) if started.elapsed() >= HANG_GUARD => {
                return Err(err).context(format!(
                    "hung: the tracer pipe {pipe_name} was not openable within {HANG_GUARD:?}"
                ));
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

/// The SDDL string of the descriptor the pipe's instance carries, DACL and
/// mandatory label included.
async fn pipe_sddl(pipe_name: &str) -> anyhow::Result<String> {
    let client = open_pipe(pipe_name).await?;
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `client` holds a valid pipe handle for the call; `descriptor`
    // receives a LocalAlloc'd descriptor freed below.
    let err = unsafe {
        GetSecurityInfo(
            HANDLE(client.as_raw_handle()),
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            Some(&raw mut descriptor),
        )
    };
    ensure!(
        err.0 == 0,
        "GetSecurityInfo on the tracer pipe failed with error {}",
        err.0
    );
    let mut sddl = PWSTR::null();
    let mut len = 0u32;
    // SAFETY: `descriptor` is the valid descriptor read above; `sddl`
    // receives a LocalAlloc'd string freed below.
    let converted = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION,
            &raw mut sddl,
            Some(&raw mut len),
        )
    };
    // SAFETY: `descriptor` is the descriptor GetSecurityInfo allocated.
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    converted.context("converting the pipe's descriptor to SDDL")?;
    let sddl = LocalString(sddl);
    // SAFETY: `sddl` is the NUL-terminated string the conversion allocated,
    // alive until `sddl` drops.
    let text = unsafe { U16CStr::from_ptr_str(sddl.0.0.cast_const()) }.to_string()?;
    Ok(text)
}

#[tokio::test]
async fn the_tracer_pipe_admits_only_system_and_its_owner() -> anyhow::Result<()> {
    let case = Case::new()?;
    let tracer = case.spawn_tracer("ping -n 60 127.0.0.1 >nul")?;

    let sddl = pipe_sddl(&case.pipe_name).await?;
    let (own_sid, elevated) = own_token_sid_and_elevation()?;

    ensure!(
        sddl.starts_with("D:P"),
        "the tracer pipe has no protected DACL: {sddl}"
    );
    for group in ["WD", "AN", "AU", "BU"] {
        ensure!(
            !sddl.contains(&format!(";;;{group})")),
            "the tracer pipe admits {group}, which is not SYSTEM, Administrators or this user: {sddl}"
        );
    }
    if elevated {
        ensure!(
            sddl.contains(";;;BA)"),
            "an elevated tracer pipe does not admit Administrators: {sddl}"
        );
        ensure!(
            sddl.contains(";;;HI)"),
            "an elevated tracer pipe has no High mandatory label: {sddl}"
        );
    } else {
        ensure!(
            sddl.contains(&format!(";;;{own_sid})")),
            "the tracer pipe does not admit this user's SID {own_sid}: {sddl}"
        );
    }

    drop(tracer);
    remove_test_dir(&case.dir).await
}

#[tokio::test]
async fn the_tracer_pipe_reports_the_tracer_as_its_server() -> anyhow::Result<()> {
    let case = Case::new()?;
    let tracer = case.spawn_tracer("ping -n 60 127.0.0.1 >nul")?;

    let stream = connect(&case.pipe_name).await?;
    let observed = stream.peer_creds()?.pid();
    ensure!(
        observed == Some(tracer.0.id()),
        "the tracer pipe's server pid is not the spawned tracer's: {observed:?}"
    );

    drop(tracer);
    remove_test_dir(&case.dir).await
}

/// Dump every thread's stack of the hung tracer with cdb, non-invasively, into
/// `stacks.txt` in the test dir. Returns the phrase naming the result for the
/// failure message.
async fn capture_stacks(tracer: &TracerProcess, dir: &Path) -> String {
    let cdb = Path::new(CDB_PATH);
    if !cdb.exists() {
        return "no cdb; no stacks captured".to_owned();
    }
    let stacks = dir.join("stacks.txt");
    match run_cdb(cdb, tracer.0.id(), &stacks).await {
        Ok(()) => format!("stacks: {}", stacks.display()),
        Err(err) => format!("stacks: {} (cdb failed: {err:#})", stacks.display()),
    }
}

async fn run_cdb(cdb: &Path, pid: u32, stacks: &Path) -> anyhow::Result<()> {
    let out = std::fs::File::create(stacks).context("creating stacks.txt")?;
    let err = out.try_clone().context("cloning the stacks.txt handle")?;
    let mut child = Command::new(cdb)
        .arg("-pv")
        .arg("-p")
        .arg(pid.to_string())
        .arg("-c")
        .arg("~*k; q")
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .context("spawning cdb")?;
    let started = Instant::now();
    while child.try_wait()?.is_none() {
        if started.elapsed() >= CDB_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            bail!("cdb did not finish within {CDB_TIMEOUT:?}");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(())
}

/// Remove the test dir after a passing run. A grandchild left by a child that
/// exited by itself (whose cwd is this dir) is taken down by the job object as
/// the tracer exits, which can lag the tracer's own exit; after a Stop the job
/// was already terminated. Removal is retried up to the hang guard.
async fn remove_test_dir(dir: &Path) -> anyhow::Result<()> {
    let started = Instant::now();
    loop {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return Ok(()),
            Err(err) if started.elapsed() >= HANG_GUARD => {
                return Err(err).with_context(|| {
                    format!(
                        "hung: {} not removable within {HANG_GUARD:?}",
                        dir.display()
                    )
                });
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}
