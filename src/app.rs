use drain::alerts::{self, AlertState};
use drain::history::History;
use drain::menu::{self, Contents};
use drain::periods::periods;
use drain::recorder::{Reading, Recorder};
use drain::{power, process};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSMenu, NSMenuDelegate,
    NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSNotification, NSObject, NSObjectProtocol, NSString};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use std::cell::{OnceCell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;

#[derive(Default)]
struct State {
    recorder: Recorder,
    alerts: AlertState,
    history: Option<History>,
    history_failed: bool,
    reading: Option<Reading>,
    title: String,
}

#[derive(Default)]
struct Ivars {
    state: RefCell<State>,
    item: OnceCell<Retained<NSStatusItem>>,
}

thread_local! {
    static APP: OnceCell<Retained<Delegate>> = const { OnceCell::new() };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and Delegate does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _: &NSNotification) {
            self.start();
        }
    }

    unsafe impl NSMenuDelegate for Delegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            self.fill(menu);
        }
    }

    impl Delegate {
        #[unsafe(method(toggleLogin:))]
        fn toggle_login(&self, _: Option<&AnyObject>) {
            // SAFETY: these calls have no preconditions beyond running in an app bundle.
            unsafe {
                let service = SMAppService::mainAppService();
                let result = if service.status() == SMAppServiceStatus::Enabled {
                    service.unregisterAndReturnError()
                } else {
                    service.registerAndReturnError()
                };
                if let Err(e) = result {
                    eprintln!("Open at Login: {e}");
                }
            }
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars::default());
        // SAFETY: NSObject's init has this signature.
        unsafe { msg_send![super(this), init] }
    }

    fn start(&self) {
        let mtm = self.mtm();
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        menu.setDelegate(Some(ProtocolObject::from_ref(self)));
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        item.setMenu(Some(&menu));
        let _ = self.ivars().item.set(item);

        let history = history_path().map(|path| History::open(path, power::now()));
        {
            let mut state = self.ivars().state.borrow_mut();
            state.history_failed = !matches!(history, Some(Ok(_)));
            state.history = history.and_then(Result::ok);
        }
        power::on_change(power_changed);
        self.refresh();

        #[cfg(debug_assertions)]
        if std::env::args().any(|a| a == "--test-alerts") {
            alerts::send(&alerts::Alert::Correction { from: 16, to: 10 });
            alerts::send(&alerts::Alert::HighDrain { watts: 40.0 });
        }
    }

    fn refresh(&self) {
        let mut state = self.ivars().state.borrow_mut();
        let state = &mut *state;
        state.reading = power::read();
        if let Some(reading) = state.reading
            && let Some(sample) = state.recorder.observe(reading, || process::snapshot().ok())
        {
            if let Some(history) = &state.history {
                state.history_failed = history.append(&sample).is_err();
            }
            if let Some(alert) = state.alerts.update(&sample) {
                alerts::send(&alert);
            }
        }
        let title = menu::title(state.reading.as_ref());
        if title != state.title
            && let Some(button) = self
                .ivars()
                .item
                .get()
                .and_then(|item| item.button(self.mtm()))
        {
            button.setTitle(&NSString::from_str(&title));
            state.title = title;
        }
    }

    fn fill(&self, menu: &NSMenu) {
        let state = self.ivars().state.borrow();
        let samples = state
            .history
            .as_ref()
            .and_then(|h| h.load().ok())
            .unwrap_or_default();
        let contents = Contents {
            reading: state.reading.as_ref(),
            periods: &periods(&samples),
            history_failed: state.history_failed,
            // SAFETY: reading the status has no preconditions.
            opens_at_login: unsafe {
                SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled
            },
        };
        menu::fill(menu, &contents, self, self.mtm());
    }
}

extern "C-unwind" fn power_changed(_: *mut c_void) {
    APP.with(|app| {
        if let Some(app) = app.get() {
            app.refresh();
        }
    });
}

fn history_path() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    Some(home.join("Library/Application Support/Drain/history.jsonl"))
}

pub fn run() {
    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let delegate = Delegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    APP.with(|cell| {
        let _ = cell.set(delegate);
    });
    app.run();
}
