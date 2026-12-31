use drain::alerts::{self, Alert, AlertState};
use drain::history::History;
use drain::menu::{self, Contents};
use drain::periods::periods;
use drain::recorder::{Reading, Recorder};
use drain::running::{self, Running};
use drain::{power, process};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationActivationPolicy,
    NSApplicationDelegate, NSCellImagePosition, NSImage, NSMenu, NSMenuDelegate, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{
    NSData, NSNotification, NSObject, NSObjectProtocol, NSSize, NSString, ns_string,
};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use std::cell::{OnceCell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::thread;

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
        #[unsafe(method(shutDownSimulators:))]
        fn shut_down_simulators(&self, _: Option<&AnyObject>) {
            thread::spawn(|| {
                if !running::shut_down_simulators() {
                    let what = "the simulators".to_string();
                    alerts::send(&Alert::StopFailed { what }, None);
                }
            });
        }

        #[unsafe(method(stopContainers:))]
        fn stop_containers(&self, _: Option<&AnyObject>) {
            let running = Running::detect();
            if running.containers.is_empty() || !self.confirm_stop(&running) {
                return;
            }
            thread::spawn(move || {
                let failed = running.stop_containers();
                if failed > 0 {
                    let what = running::count(failed, "container");
                    alerts::send(&Alert::StopFailed { what }, None);
                }
            });
        }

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
        if let (Some(button), Some(logo)) = (item.button(mtm), logo()) {
            button.setImage(Some(&logo));
            button.setImagePosition(NSCellImagePosition::ImageLeading);
        }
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
            announce(Alert::Unplugged);
            announce(Alert::HighDrain {
                watts: 40.0,
                busiest: Some("Simulator".to_string()),
            });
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
                announce(alert);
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

    fn confirm_stop(&self, running: &Running) -> bool {
        let names: Vec<_> = running.containers.iter().map(|c| c.name.as_str()).collect();
        let mtm = self.mtm();
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(&format!(
            "Stop {}?",
            running::count(names.len(), "container")
        )));
        alert.setInformativeText(&NSString::from_str(&format!(
            "They are not deleted, and you can start them again.\n\n{}",
            names.join("\n")
        )));
        alert.addButtonWithTitle(ns_string!("Stop"));
        alert.addButtonWithTitle(ns_string!("Cancel"));
        NSApplication::sharedApplication(mtm).activate();
        alert.runModal() == NSAlertFirstButtonReturn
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
            running: &Running::detect(),
            history_failed: state.history_failed,
            // SAFETY: reading the status has no preconditions.
            opens_at_login: unsafe {
                SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled
            },
        };
        menu::fill(menu, &contents, self, self.mtm());
    }
}

fn logo() -> Option<Retained<NSImage>> {
    let png = NSData::with_bytes(include_bytes!("../assets/menubar.png"));
    let image = NSImage::initWithData(NSImage::alloc(), &png)?;
    image.setSize(NSSize::new(12.0, 18.0));
    image.setTemplate(true);
    Some(image)
}

fn announce(alert: Alert) {
    if matches!(alert, Alert::Correction { .. }) {
        return alerts::send(&alert, None);
    }
    thread::spawn(move || alerts::send(&alert, Running::detect().summary().as_deref()));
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
