//! The extension's principal class, `RTShareViewController`: a
//! `UIViewController` that, once its view has loaded, writes each item the
//! share brings into the App Group's share inbox ([`Inbox`]) and then
//! completes the request. [`classify`] decides from each provider's
//! registered types whether it is a file (copied from the provider's
//! temporary file, or from its file URL inside the URL's security scope), a
//! link or text; a file over
//! [`FILE_MAX_BYTES`](rustling_tulip_ios_share::FILE_MAX_BYTES) is skipped.
//! The first item that passes its checks clears an earlier share still
//! pending ([`Inbox::land_file`], [`Inbox::land_text`]); one that fails
//! them clears nothing.
//! The request ([`Request`]) closes when every provider has answered or
//! after [`DEADLINE_SECS`], whichever comes first, and an answer after that
//! writes nothing; it completes once, when no admitted write is still
//! running, or at a backstop of twice the deadline whatever still runs.
//! Once at least one item has landed, it asks iOS to open the app
//! ([`OPEN_APP_URL`](rustling_tulip_ios_share::OPEN_APP_URL)) through the
//! responder chain, as an extension cannot reach `UIApplication` directly;
//! the app reads the inbox when it comes to the foreground. Its tracing
//! events go to the system log through `NSLog` ([`crate::nslog`]).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use block2::Block;
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime, MainThreadBound};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol, ProtocolObject};
use objc2::{ClassType, MainThreadOnly, Message, define_class, msg_send};
use objc2_foundation::{
    NSData, NSDictionary, NSError, NSExtensionContext, NSExtensionItem, NSFileManager,
    NSItemProvider, NSObject, NSSecureCoding, NSString, NSURL,
};
use objc2_ui_kit::{UIApplication, UIResponder, UIViewController};
use rustling_tulip_ios_share::{
    Admitted, ClearOnce, Completion, DEADLINE_SECS, FILE_URL_TYPE, GROUP_FOLDER, GROUP_ID, Inbox,
    ItemKind, OPEN_APP_URL, Request, TEXT_TYPE, TextKind, URL_TYPE, WriteError, classify,
    file_type, now_ms,
};

define_class!(
    // SAFETY:
    // - UIViewController asks a subclass that overrides viewDidLoad to call the superclass's
    //   implementation, which this class does first.
    // - RTShareViewController does not implement Drop.
    #[unsafe(super(UIViewController, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RTShareViewController"]
    struct RTShareViewController;

    impl RTShareViewController {
        #[unsafe(method(viewDidLoad))]
        fn view_did_load(&self) {
            // SAFETY: viewDidLoad takes no arguments and returns nothing.
            let () = unsafe { msg_send![super(self), viewDidLoad] };
            crate::nslog::install();
            self.take_items();
        }
    }

    unsafe impl NSObjectProtocol for RTShareViewController {}
);

impl RTShareViewController {
    /// Writes every shared item into the inbox, then completes the request
    /// once, as [`Request`] decides. With no inbox or no items it completes
    /// at once.
    fn take_items(&self) {
        let Some(context) = self.extensionContext() else {
            tracing::warn!("share: the view controller has no extension context");
            return;
        };
        let providers = providers(&context);
        let pending = Arc::new(Pending {
            request: Request::new(providers.len()),
            cleared: ClearOnce::default(),
            context: MainThreadBound::new(context, self.mtm()),
            controller: MainThreadBound::new(self.retain(), self.mtm()),
        });
        let Some(dir) = group_inbox() else {
            tracing::warn!("share: the App Group container is not available");
            pending.expire();
            return;
        };
        if providers.is_empty() {
            pending.expire();
            return;
        }
        start_deadline(&pending);
        let inbox = Arc::new(Inbox::new(dir));
        for provider in providers {
            take(&provider, &inbox, &pending);
        }
    }
}

/// Closes the request after [`DEADLINE_SECS`] on the main queue, and
/// completes it at twice that whatever write is still running.
fn start_deadline(pending: &Arc<Pending>) {
    let timer = Arc::clone(pending);
    after(DEADLINE_SECS, move || {
        if timer.expire() {
            tracing::warn!("share: the deadline passed before every attachment answered");
        }
    });
    let backstop = Arc::clone(pending);
    after(DEADLINE_SECS.saturating_mul(2), move || {
        if backstop.backstop() {
            tracing::warn!(
                "share: a write was still running at the backstop; the request completes"
            );
        }
    });
}

/// Runs `work` on the main queue after `secs` seconds.
fn after(secs: u64, work: impl FnOnce() + Send + 'static) {
    let nanos = Duration::from_secs(secs).as_nanos();
    let when = DispatchTime::NOW.time(i64::try_from(nanos).unwrap_or(i64::MAX));
    if DispatchQueue::main().after(when, work).is_err() {
        tracing::warn!(secs, "share: a deadline timer could not be queued");
    }
}

/// The share's [`Request`] and the [`ClearOnce`] that empties an earlier
/// share before this share's first write: it completes once, on the main
/// thread, opening the app first when an item landed.
struct Pending {
    request: Request,
    cleared: ClearOnce,
    context: MainThreadBound<Retained<NSExtensionContext>>,
    controller: MainThreadBound<Retained<RTShareViewController>>,
}

impl Pending {
    /// Admits an answer's write; `None` once the request is closed.
    fn admit(&self) -> Option<Admitted> {
        self.request.admit()
    }

    /// An admitted write is done, its item `landed` or not.
    fn finish(self: &Arc<Self>, admitted: Admitted, landed: bool) {
        self.settle(self.request.finish(admitted, landed));
    }

    /// A provider answered with nothing to write.
    fn answer_without_write(self: &Arc<Self>) {
        self.settle(self.request.answer_without_write());
    }

    /// The deadline passed, or there is nothing to wait for; true when this
    /// completes the request.
    fn expire(self: &Arc<Self>) -> bool {
        self.settle(self.request.expire())
    }

    /// The backstop passed; true when this completes the request.
    fn backstop(self: &Arc<Self>) -> bool {
        self.settle(self.request.backstop())
    }

    /// Completes the request when `done` says so; true when it did.
    fn settle(self: &Arc<Self>, done: Option<Completion>) -> bool {
        let Some(completion) = done else {
            return false;
        };
        self.complete(completion.open_app);
        true
    }

    /// On a later turn of the main queue, never inside the caller (which may
    /// be `viewDidLoad`, before the view is in a window and its responder
    /// chain reaches the app): asks iOS to open the app when `open_app`,
    /// then completes the request, returning no items.
    fn complete(self: &Arc<Self>, open_app: bool) {
        let pending = Arc::clone(self);
        DispatchQueue::main().exec_async(move || {
            pending.controller.get_on_main(|controller| {
                if open_app {
                    open_app_from(controller);
                }
                let context = pending.context.get(controller.mtm());
                // SAFETY: no items are returned and no completion is asked for.
                unsafe { context.completeRequestReturningItems_completionHandler(None, None) };
            });
        });
    }
}

/// Asks iOS to open [`OPEN_APP_URL`] through the `UIApplication` found up
/// `controller`'s responder chain, as an extension cannot call
/// `sharedApplication`.
fn open_app_from(controller: &RTShareViewController) {
    let Some(app) = application(controller) else {
        tracing::warn!("share: no UIApplication in the responder chain; the app is not opened");
        return;
    };
    let Some(url) = NSURL::URLWithString(&NSString::from_str(OPEN_APP_URL)) else {
        tracing::warn!("share: the app's URL does not parse; the app is not opened");
        return;
    };
    let options: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::new();
    let handler: Option<&Block<dyn Fn(Bool)>> = None;
    // SAFETY: `app` is a UIApplication, which answers openURL:options:completionHandler:
    // with a URL, an options dictionary (empty, so no key or value can be of the wrong type)
    // and a nullable completion block, and returns nothing; this runs on the main thread.
    unsafe {
        let () = msg_send![&*app, openURL: &*url, options: &*options, completionHandler: handler];
    }
    tracing::info!("share: asked iOS to open the app");
}

/// The first responder up `controller`'s chain that is the `UIApplication`.
fn application(controller: &RTShareViewController) -> Option<Retained<UIResponder>> {
    let mut next = controller.nextResponder();
    while let Some(responder) = next {
        if responder.isKindOfClass(UIApplication::class()) {
            return Some(responder);
        }
        next = responder.nextResponder();
    }
    None
}

/// Every attachment of every input item.
fn providers(context: &NSExtensionContext) -> Vec<Retained<NSItemProvider>> {
    context
        .inputItems()
        .to_vec()
        .into_iter()
        .filter_map(|item| item.downcast::<NSExtensionItem>().ok())
        .filter_map(|item| item.attachments())
        .flat_map(|attachments| attachments.to_vec())
        .collect()
}

/// The share inbox in the App Group container, as the app finds it;
/// `None` while the extension is not signed into the group.
fn group_inbox() -> Option<PathBuf> {
    let container = NSFileManager::defaultManager()
        .containerURLForSecurityApplicationGroupIdentifier(&NSString::from_str(GROUP_ID))?;
    let path = container.path()?;
    Some(PathBuf::from(path.to_string()).join(GROUP_FOLDER))
}

/// Loads `provider`'s item into the inbox as [`classify`] decides from its
/// registered types; one that is none of them just answers.
fn take(provider: &NSItemProvider, inbox: &Arc<Inbox>, pending: &Arc<Pending>) {
    let names: Vec<String> = provider
        .registeredTypeIdentifiers()
        .to_vec()
        .iter()
        .map(ToString::to_string)
        .collect();
    let types: Vec<&str> = names.iter().map(String::as_str).collect();
    let (inbox, pending) = (Arc::clone(inbox), Arc::clone(pending));
    match classify(&types) {
        Some(ItemKind::File) => match file_type(&types) {
            Some(kind) => load_file(provider, kind, inbox, pending),
            None => load_item(provider, FILE_URL_TYPE, TextKind::Url, inbox, pending),
        },
        Some(ItemKind::Url) => load_item(provider, URL_TYPE, TextKind::Url, inbox, pending),
        Some(ItemKind::Text) => load_item(provider, TEXT_TYPE, TextKind::Text, inbox, pending),
        None => {
            tracing::info!("share: an attachment is no file, link or text; it is passed over");
            pending.answer_without_write();
        }
    }
}

/// Copies `provider`'s file, loaded as type `kind`, into the inbox inside
/// the load's completion, as the temporary file is removed once it returns.
fn load_file(provider: &NSItemProvider, kind: &str, inbox: Arc<Inbox>, pending: Arc<Pending>) {
    let suggested = provider.suggestedName().map(|name| name.to_string());
    let block = RcBlock::new(move |url: *mut NSURL, error: *mut NSError| {
        // SAFETY: the provider hands the completion a live URL, or null with a live error,
        // for the call.
        let (url, error) = unsafe { (url.as_ref(), error.as_ref()) };
        let Some(path) = url.and_then(NSURL::path) else {
            let why = error.map(|error| error.localizedDescription().to_string());
            tracing::warn!(error = ?why, "share: a shared file could not be loaded");
            pending.answer_without_write();
            return;
        };
        let Some(admitted) = pending.admit() else {
            tracing::warn!("share: a file answered after the request closed; it is dropped");
            return;
        };
        let source = path.to_string();
        let landed = copy_in(&inbox, Path::new(&source), suggested.as_deref(), &pending);
        pending.finish(admitted, landed);
    });
    // SAFETY: the completion touches only the inbox and the request, which are safe on the
    // queue it runs on.
    let _progress = unsafe {
        provider.loadFileRepresentationForTypeIdentifier_completionHandler(
            &NSString::from_str(kind),
            &block,
        )
    };
}

/// Logs what the clear of an earlier share that an item ran did.
fn log_clear(cleared: &io::Result<Option<usize>>) {
    match cleared {
        Ok(Some(removed)) if *removed > 0 => {
            tracing::info!(removed, "share: an earlier pending share is replaced");
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(error = %err, "share: the earlier pending share could not be cleared");
        }
    }
}

/// Writes the file at `path` into the inbox, named as its own file name or
/// else `suggested`, clearing an earlier share first once it passes its
/// checks; true when it landed. A file over the cap is skipped.
fn copy_in(inbox: &Inbox, path: &Path, suggested: Option<&str>, pending: &Pending) -> bool {
    let own = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    let name = own.as_deref().or(suggested).unwrap_or_default();
    let landing = inbox.land_file(&pending.cleared, path, name, now_ms());
    log_clear(&landing.cleared);
    match landing.written {
        Ok(id) => {
            tracing::info!(id, "share: a file is in the inbox");
            true
        }
        Err(WriteError::TooLarge(bytes)) => {
            tracing::warn!(
                bytes,
                "share: a shared file is over the 64 MiB cap; it is skipped"
            );
            false
        }
        Err(err) => {
            tracing::warn!(error = %err, "share: a shared file could not be written");
            false
        }
    }
}

/// Loads `provider`'s item of type `type_id` into the inbox as a `kind`
/// item, or as a file when it is a file URL.
fn load_item(
    provider: &NSItemProvider,
    type_id: &str,
    kind: TextKind,
    inbox: Arc<Inbox>,
    pending: Arc<Pending>,
) {
    let block = RcBlock::new(
        move |item: *mut ProtocolObject<dyn NSSecureCoding>, error: *mut NSError| {
            // SAFETY: the provider hands the completion a live item, or null with a live
            // error, for the call.
            let (item, error) = unsafe { (item.cast::<AnyObject>().as_ref(), error.as_ref()) };
            let Some(item) = item else {
                let why = error.map(|error| error.localizedDescription().to_string());
                tracing::warn!(error = ?why, "share: a link or text could not be loaded");
                pending.answer_without_write();
                return;
            };
            let Some(admitted) = pending.admit() else {
                tracing::warn!("share: an item answered after the request closed; it is dropped");
                return;
            };
            let landed = write_loaded(&inbox, kind, item, &pending);
            pending.finish(admitted, landed);
        },
    );
    // SAFETY: the block is live for the call and the provider copies it; the completion
    // touches only the inbox and the request, which are safe on the queue it runs on.
    unsafe {
        provider.loadItemForTypeIdentifier_options_completionHandler(
            &NSString::from_str(type_id),
            None,
            RcBlock::as_ptr(&block),
        );
    }
}

/// Writes what a load gave, `item`, into the inbox: a file URL's file as a
/// file item, read inside the URL's security scope, anything else holding
/// text as a `kind` item; true when an item landed.
fn write_loaded(inbox: &Inbox, kind: TextKind, item: &AnyObject, pending: &Pending) -> bool {
    if let Some(url) = item.downcast_ref::<NSURL>()
        && url.isFileURL()
    {
        let Some(path) = url.path() else {
            tracing::warn!("share: a shared file URL has no path");
            return false;
        };
        let access = ScopedAccess::start(url);
        if !access.started {
            tracing::debug!("share: the file URL is not security-scoped");
        }
        let landed = copy_in(inbox, Path::new(&path.to_string()), None, pending);
        drop(access);
        return landed;
    }
    let Some(text) = item_text(item) else {
        tracing::warn!("share: a shared link or text holds no string");
        return false;
    };
    let landing = inbox.land_text(&pending.cleared, kind, &text, now_ms());
    log_clear(&landing.cleared);
    match landing.written {
        Ok(id) => {
            tracing::info!(id, "share: a link or text is in the inbox");
            true
        }
        Err(err) => {
            tracing::warn!(error = %err, "share: a link or text could not be written");
            false
        }
    }
}

/// Access to a file URL's security-scoped file while it lives: started when
/// it is made, and stopped when it drops only if the start took, as each
/// start that returns true must be balanced by one stop.
struct ScopedAccess<'a> {
    url: &'a NSURL,
    started: bool,
}

impl<'a> ScopedAccess<'a> {
    /// Starts access to `url`'s file; `started` is false for a URL that is
    /// not security-scoped, whose file is read without it.
    fn start(url: &'a NSURL) -> Self {
        // SAFETY: `url` is a live file URL for the guard's lifetime; the call takes no
        // arguments and returns whether access began, which Drop balances.
        let started = unsafe { url.startAccessingSecurityScopedResource() };
        Self { url, started }
    }
}

impl Drop for ScopedAccess<'_> {
    fn drop(&mut self) {
        if self.started {
            // SAFETY: access to `url` was started by this guard and is stopped once, here.
            unsafe { self.url.stopAccessingSecurityScopedResource() };
        }
    }
}

/// The text a loaded item holds: a URL's absolute string, a string, or
/// data that is UTF-8.
fn item_text(item: &AnyObject) -> Option<String> {
    if let Some(url) = item.downcast_ref::<NSURL>() {
        return url.absoluteString().map(|text| text.to_string());
    }
    if let Some(data) = item.downcast_ref::<NSData>() {
        return String::from_utf8(data.to_vec()).ok();
    }
    item.downcast_ref::<NSString>().map(ToString::to_string)
}

/// Registers the class with the Objective-C runtime before `NSExtensionMain`
/// looks the principal class up by name.
extern "C" fn register_class() {
    let _ = RTShareViewController::class();
}

/// Runs [`register_class`] as one of the executable's initializers.
#[used]
#[unsafe(link_section = "__DATA,__mod_init_func")]
static REGISTER_CLASS: extern "C" fn() = register_class;
