mod style;

use crate::state::{DesktopSettings, Pairing, Role, State, DEFAULT_PORT};
use crate::{client, clipboard, pairing, server, tls};
use eframe::egui::{self, ViewportCommand};
use ksni::blocking::TrayMethods;
use ksni::menu::{MenuItem, StandardItem};
use std::cell::RefCell;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;
use style::{section, surface, BASE, GAP, GREEN};
use tokio::net::TcpListener;
use tokio::runtime::{Handle, Runtime};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

const PROJECT_PAGE: &str = "https://github.com/fredjunior54/clipwire";
const UI_TICK: Duration = Duration::from_millis(150);
const COMPARISON_TIMEOUT: Duration = Duration::from_secs(90);

type Events = mpsc::UnboundedSender<Event>;

struct Approval {
    code: u32,
    peer: String,
    answer: oneshot::Sender<bool>,
}

enum Event {
    Status(String),
    ClipboardLimit(bool),
    Approve(Approval),
    Paired(String, String),
    Waiting,
}

async fn confirm(events: Events, peer: String, code: u32) -> Result<bool, String> {
    let (answer, decision) = oneshot::channel();
    events
        .send(Event::Approve(Approval { code, peer, answer }))
        .map_err(|_| "Pairing window is unavailable.")?;
    match tokio::time::timeout(COMPARISON_TIMEOUT, decision).await {
        Ok(Ok(approved)) => {
            if approved {
                let _ = events.send(Event::Waiting);
            }
            Ok(approved)
        }
        Ok(Err(_)) | Err(_) => Ok(false),
    }
}

struct Job {
    handle: JoinHandle<Result<(), String>>,
    stop: Option<oneshot::Sender<()>>,
    events: mpsc::UnboundedReceiver<Event>,
}

const INSTANCE_NAME: &str = "io.github.fredjunior54.ClipWire";
const INSTANCE_PATH: &str = "/io/github/fredjunior54/ClipWire";

#[derive(Default)]
struct Window {
    visible: AtomicBool,
    quit: AtomicBool,
    focus: AtomicBool,
    tray_available: AtomicBool,
}

impl Window {
    fn toggle(&self) {
        self.visible.fetch_xor(true, Ordering::Relaxed);
    }

    fn quit(&self) {
        self.quit.store(true, Ordering::Relaxed);
    }
}

struct Instance(Arc<Window>);

#[zbus::interface(name = "io.github.fredjunior54.ClipWire")]
impl Instance {
    fn show_window(&self) {
        self.0.focus.store(true, Ordering::Relaxed);
        self.0.visible.store(true, Ordering::Relaxed);
    }
}

async fn register_instance(window: Arc<Window>) -> zbus::Result<zbus::Connection> {
    zbus::connection::Builder::session()?
        .serve_at(INSTANCE_PATH, Instance(window))?
        .name(INSTANCE_NAME)?
        .build()
        .await
}

async fn show_running_window() -> Result<(), String> {
    let result = tokio::time::timeout(Duration::from_secs(2), async {
        let bus = zbus::Connection::session().await?;
        loop {
            let result = bus
                .call_method(
                    Some(INSTANCE_NAME),
                    INSTANCE_PATH,
                    Some(INSTANCE_NAME),
                    "ShowWindow",
                    &(),
                )
                .await;
            match result {
                Ok(_) => return Ok(()),
                Err(zbus::Error::MethodError(name, _, _))
                    if name.as_str() == "org.freedesktop.DBus.Error.ServiceUnknown" =>
                {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(error) => return Err(error),
            }
        }
    })
    .await;
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(format!(
            "ClipWire is already running, but its window could not be opened: {error}"
        )),
        Err(_) => Err("ClipWire is already running, but window activation timed out.".into()),
    }
}

struct Tray {
    window: Arc<Window>,
    icon: ksni::Icon,
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "clipwire".into()
    }
    fn title(&self) -> String {
        "ClipWire".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![self.icon.clone()]
    }
    fn activate(&mut self, _: i32, _: i32) {
        self.window.toggle();
    }
    fn watcher_online(&self) {
        self.window.tray_available.store(true, Ordering::Relaxed);
    }
    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        self.window.tray_available.store(false, Ordering::Relaxed);
        true
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let label = if self.window.visible.load(Ordering::Relaxed) {
            "Hide ClipWire"
        } else {
            "Show ClipWire"
        };
        vec![
            StandardItem {
                label: label.into(),
                activate: Box::new(|tray: &mut Self| tray.window.toggle()),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|tray: &mut Self| tray.window.quit()),
                ..Default::default()
            }
            .into(),
        ]
    }
}

pub fn run(start_minimized: bool) -> Result<(), String> {
    let runtime = Runtime::new().map_err(|e| format!("Start application runtime: {e}"))?;
    let state = State::open()?;
    let lock = state
        .instance_lock()
        .map_err(|e| format!("Open ClipWire instance lock: {e}"))?;
    match lock.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) if start_minimized => return Ok(()),
        Err(std::fs::TryLockError::WouldBlock) => return runtime.block_on(show_running_window()),
        Err(e) => return Err(format!("Lock the ClipWire instance: {e}")),
    }
    let window = Arc::new(Window::default());
    window.visible.store(!start_minimized, Ordering::Relaxed);
    let instance = match runtime.block_on(register_instance(window.clone())) {
        Ok(instance) => Some(instance),
        Err(zbus::Error::NameTaken) if start_minimized => return Ok(()),
        Err(zbus::Error::NameTaken) => return runtime.block_on(show_running_window()),
        Err(error) => {
            tracing::debug!(%error, "Desktop activation service unavailable");
            None
        }
    };
    let settings = state.desktop_settings()?;
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .map_err(|e| format!("Decode ClipWire icon: {e}"))?;
    // A watcher present at startup only triggers a callback when it goes offline.
    window.tray_available.store(true, Ordering::Relaxed);
    let tray = match (Tray {
        window: window.clone(),
        icon: ksni::Icon {
            width: icon.width as i32,
            height: icon.height as i32,
            data: icon
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[3], p[0], p[1], p[2]])
                .collect(),
        },
    })
    .assume_sni_available(true)
    .spawn()
    {
        Ok(tray) => Some(tray),
        Err(error) => {
            window.tray_available.store(false, Ordering::Relaxed);
            tracing::warn!(%error, "Could not start the system tray service");
            None
        }
    };
    if start_minimized && !window.tray_available.load(Ordering::Relaxed) {
        tracing::warn!("System tray unavailable; opening the main window instead");
        window.visible.store(true, Ordering::Relaxed);
    }
    let app = Rc::new(RefCell::new(App::new(
        runtime.handle().clone(),
        state,
        settings,
    )));
    let result = loop {
        if window.quit.load(Ordering::Relaxed) {
            break Ok(());
        }
        if window.visible.load(Ordering::Relaxed) {
            if let Some(tray) = &tray {
                tray.update(|_| ());
            }
            if let Err(error) = open_window(
                window.clone(),
                icon.clone(),
                app.clone(),
                instance.is_some(),
            ) {
                break Err(error);
            }
            if let Some(tray) = &tray {
                tray.update(|_| ());
            }
        }
        while !window.visible.load(Ordering::Relaxed) && !window.quit.load(Ordering::Relaxed) {
            let mut app = app.borrow_mut();
            app.poll_job();
            if app.approval.is_some() {
                window.visible.store(true, Ordering::Relaxed);
                break;
            }
            std::thread::sleep(UI_TICK);
        }
    };
    if let Some(tray) = tray {
        tray.shutdown();
    }
    let mut app = app.borrow_mut();
    app.stop_job();
    let stopped = app.job.take().is_none_or(|job| {
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), job.handle)
                .await
                .is_ok()
        })
    });
    let has_cleanup = app.cleanup.is_some();
    let result = if has_cleanup && stopped {
        app.finish_cleanup();
        result.and(app.error.take().map_or(Ok(()), Err))
    } else if has_cleanup {
        result.and(Err(
            "The session did not stop in time to complete the reset.".into(),
        ))
    } else {
        result
    };
    drop(instance);
    runtime.shutdown_timeout(Duration::from_secs(2));
    result
}

fn open_window(
    window: Arc<Window>,
    icon: egui::IconData,
    app: Rc<RefCell<App>>,
    can_relaunch: bool,
) -> Result<(), String> {
    eframe::run_native(
        "ClipWire",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_app_id("clipwire")
                .with_transparent(false)
                .with_icon(icon)
                .with_inner_size([500.0, 460.0])
                .with_min_inner_size([340.0, 340.0]),
            ..Default::default()
        },
        Box::new(move |cc| {
            style::install(&cc.egui_ctx);
            Ok(Box::new(WindowView {
                window,
                app,
                can_relaunch,
                about_artwork: None,
            }))
        }),
    )
    .map_err(|e| format!("Open ClipWire window: {e}"))
}

struct WindowView {
    window: Arc<Window>,
    app: Rc<RefCell<App>>,
    can_relaunch: bool,
    about_artwork: Option<egui::TextureHandle>,
}

impl eframe::App for WindowView {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        ctx.request_repaint_after(UI_TICK);
        let mut app = self.app.borrow_mut();
        let closing = ctx.input(|input| input.viewport().close_requested());
        let quit = self.window.quit.load(Ordering::Relaxed);
        let hide = closing || !self.window.visible.load(Ordering::Relaxed);
        let can_hide = self.can_relaunch || self.window.tray_available.load(Ordering::Relaxed);
        if quit || hide && can_hide {
            app.decline();
            app.about_open = false;
            self.window.visible.store(false, Ordering::Relaxed);
            if !closing {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        } else {
            if hide {
                self.window.visible.store(true, Ordering::Relaxed);
                if closing {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                }
            }
            if self.window.focus.swap(false, Ordering::Relaxed) {
                if ctx.input(|input| input.viewport().minimized == Some(true)) {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                }
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            app.poll_job();
        }
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        BASE.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.app
            .borrow_mut()
            .draw(ui, &mut self.about_artwork, &self.window);
    }
}

enum Cleanup {
    Forget,
    Reset(Role),
}

struct App {
    runtime: Handle,
    state: State,
    role: Option<Role>,
    first_server: bool,
    listen_ip: IpAddr,
    listen_port: String,
    addresses: Vec<(IpAddr, String)>,
    host: String,
    client_port: String,
    paired: Option<(String, String)>,
    clients: Vec<(String, Option<String>)>,
    revoke: Option<String>,
    job: Option<Job>,
    approval: Option<Approval>,
    waiting: bool,
    cleanup: Option<Cleanup>,
    reset_dialog: bool,
    about_open: bool,
    project_open: Option<JoinHandle<bool>>,
    project_error: bool,
    status: String,
    clipboard_limit: bool,
    error: Option<String>,
}

impl App {
    fn new(runtime: Handle, state: State, settings: Option<DesktopSettings>) -> Self {
        let listen = settings.as_ref().map_or_else(
            || SocketAddr::from(([0, 0, 0, 0], DEFAULT_PORT)),
            |s| s.listen,
        );
        let mut app = Self {
            runtime,
            state,
            role: settings.as_ref().and_then(|s| s.role),
            first_server: false,
            listen_ip: listen.ip(),
            listen_port: listen.port().to_string(),
            addresses: listen_addresses(),
            client_port: settings
                .as_ref()
                .map_or(DEFAULT_PORT, |s| s.client_port)
                .to_string(),
            host: settings.map_or_else(String::new, |s| s.client_host),
            paired: None,
            clients: Vec::new(),
            revoke: None,
            job: None,
            approval: None,
            waiting: false,
            cleanup: None,
            reset_dialog: false,
            about_open: false,
            project_open: None,
            project_error: false,
            status: String::new(),
            clipboard_limit: false,
            error: None,
        };
        match app.role {
            Some(Role::Server) => app.start_server(),
            Some(Role::Client) => app.load_client(),
            None => (),
        }
        app
    }

    fn launch(
        &mut self,
        task: impl FnOnce(Events, oneshot::Receiver<()>) -> JoinHandle<Result<(), String>>,
    ) {
        let (outbox, events) = mpsc::unbounded_channel();
        let (stop, stopped) = oneshot::channel();
        self.error = None;
        self.clipboard_limit = false;
        self.waiting = false;
        self.job = Some(Job {
            handle: task(outbox, stopped),
            stop: Some(stop),
            events,
        });
    }

    fn preferences(&self, role: Role, listen: SocketAddr) -> DesktopSettings {
        DesktopSettings {
            role: Some(role),
            listen,
            client_host: self.host.trim().into(),
            client_port: parse_port(&self.client_port).unwrap_or(DEFAULT_PORT),
        }
    }

    fn listen_preferences(&self) -> SocketAddr {
        SocketAddr::new(
            self.listen_ip,
            parse_port(&self.listen_port).unwrap_or(DEFAULT_PORT),
        )
    }

    fn start_server(&mut self) {
        let port = match parse_port(&self.listen_port) {
            Ok(port) => port,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        let listen = SocketAddr::new(self.listen_ip, port);
        let settings = self.preferences(Role::Server, listen);
        let state = self.state.clone();
        let handle = self.runtime.clone();
        self.status = "Starting server…".into();
        self.launch(move |events, stopped| {
            handle.spawn(async move {
                let listener = bind_listener(listen).await?;
                let clipboard = Arc::from(clipboard::detect_backend()?);
                state.save_desktop_settings(&settings)?;
                let _ = events.send(Event::Status(format!("Listening on {listen}")));
                let clipboard_events = events.clone();
                server::serve(
                    listener,
                    state,
                    clipboard,
                    move |code, peer| confirm(events.clone(), peer.ip().to_string(), code),
                    move |limited| {
                        let _ = clipboard_events.send(Event::ClipboardLimit(limited));
                    },
                    async {
                        let _ = stopped.await;
                    },
                )
                .await
            })
        });
    }

    fn load_client(&mut self) {
        match self.state.pairing() {
            Ok(Some(paired)) => {
                self.paired = Some((
                    paired.address.clone(),
                    crate::state::token_id(&paired.token),
                ));
                self.start_client(paired);
            }
            Ok(None) => {
                self.paired = None;
                self.status = "Not paired".into();
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn start_client(&mut self, paired: Pairing) {
        let handle = self.runtime.clone();
        self.launch(move |events, mut stopped| {
            handle.spawn(async move {
                tokio::select! {
                    result = sync_client(paired, &events) => result,
                    _ = &mut stopped => Ok(()),
                }
            })
        });
    }

    fn start_pairing(&mut self) {
        let address = match endpoint(&self.host, &self.client_port) {
            Ok(address) => address,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        let state = self.state.clone();
        let settings = self.preferences(Role::Client, self.listen_preferences());
        let handle = self.runtime.clone();
        self.status = "Requesting pairing…".into();
        self.launch(move |events, mut stopped| handle.spawn(async move {
            tokio::select! {
                result = async {
                    state.save_desktop_settings(&settings)?;
                    let peer = address.clone();
                    let paired = pairing::run(address, &state, |code| confirm(events.clone(), peer, code)).await?;
                    let _ = events.send(Event::Paired(paired.address.clone(), crate::state::token_id(&paired.token)));
                    sync_client(paired, &events).await
                } => result,
                _ = &mut stopped => Ok(()),
            }
        }));
    }

    fn stop_job(&mut self) {
        if let Some(stop) = self.job.as_mut().and_then(|job| job.stop.take()) {
            let _ = stop.send(());
            self.status = "Stopping…".into();
        }
        self.decline();
    }

    fn decline(&mut self) {
        if let Some(approval) = self.approval.take() {
            let _ = approval.answer.send(false);
        }
    }

    fn forget(&mut self) {
        match self.state.forget_server() {
            Ok(()) => {
                self.paired = None;
                self.status = "Not paired".into();
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn request_cleanup(&mut self, cleanup: Cleanup) {
        self.cleanup = Some(cleanup);
        self.error = None;
        if self.job.is_some() {
            self.stop_job();
        } else {
            self.finish_cleanup();
        }
    }

    fn finish_cleanup(&mut self) {
        match self.cleanup.take() {
            Some(Cleanup::Forget) => self.forget(),
            Some(Cleanup::Reset(role)) => {
                let settings = self.preferences(role, self.listen_preferences());
                match self.state.reset(role, settings) {
                    Ok(settings) => {
                        self.role = None;
                        self.first_server = false;
                        self.listen_ip = settings.listen.ip();
                        self.listen_port = settings.listen.port().to_string();
                        self.host = settings.client_host;
                        self.client_port = settings.client_port.to_string();
                        self.paired = None;
                        self.clients.clear();
                        self.status = "Reset complete. Choose a device mode to continue.".into();
                        self.error = None;
                    }
                    Err(error) => self.error = Some(format!("Reset failed: {error}")),
                }
            }
            None => (),
        }
    }

    fn refresh_clients(&mut self) {
        match self.state.paired_clients() {
            Ok(clients) => self.clients = clients,
            Err(error) => self.error = Some(error),
        }
    }

    fn choose(&mut self, role: Role) {
        self.role = Some(role);
        self.error = None;
        match role {
            Role::Server => {
                self.status = "Server stopped".into();
                self.refresh_clients();
            }
            Role::Client => {
                let settings = self.preferences(role, self.listen_preferences());
                match self.state.save_desktop_settings(&settings) {
                    Ok(()) => self.load_client(),
                    Err(error) => {
                        self.role = None;
                        self.error = Some(error);
                    }
                }
            }
        }
    }
}

impl App {
    fn poll_job(&mut self) {
        if let Some(job) = &mut self.job {
            while let Ok(event) = job.events.try_recv() {
                match event {
                    Event::Status(status) if job.stop.is_some() => self.status = status,
                    Event::Status(_) => (),
                    Event::ClipboardLimit(limited) if job.stop.is_some() => {
                        self.clipboard_limit = limited
                    }
                    Event::ClipboardLimit(_) => (),
                    Event::Approve(approval)
                        if job.stop.is_some() && !approval.answer.is_closed() =>
                    {
                        self.approval = Some(approval);
                    }
                    Event::Approve(_) => (),
                    Event::Paired(address, id) => {
                        self.paired = Some((address, id));
                        self.waiting = false;
                    }
                    Event::Waiting if matches!(self.role, Some(Role::Client)) => {
                        self.waiting = true
                    }
                    Event::Waiting => (),
                }
            }
            if job.handle.is_finished() {
                if let Some(job) = self.job.take() {
                    // is_finished guarantees this does not wait on network I/O.
                    self.error = self
                        .runtime
                        .block_on(job.handle)
                        .map_err(|e| e.to_string())
                        .and_then(|r| r)
                        .err();
                }
                self.decline();
                self.clipboard_limit = false;
                self.waiting = false;
                self.status = match self.role {
                    Some(Role::Server) => {
                        self.refresh_clients();
                        "Server stopped"
                    }
                    Some(Role::Client) if self.paired.is_some() => "Disconnected",
                    _ => "Not paired",
                }
                .into();
                self.finish_cleanup();
            }
        }
        if self
            .approval
            .as_ref()
            .is_some_and(|approval| approval.answer.is_closed())
        {
            self.approval = None;
        }
    }

    fn draw(
        &mut self,
        ui: &mut egui::Ui,
        about_artwork: &mut Option<egui::TextureHandle>,
        window: &Window,
    ) {
        let (text, error) = if let Some(error) = &self.error {
            (error.as_str(), true)
        } else if self.clipboard_limit {
            (clipboard::LIMIT_NOTICE, true)
        } else if self.waiting {
            ("Waiting for server confirmation…", false)
        } else if self.status.is_empty() {
            ("Choose a device mode to get started.", false)
        } else {
            (self.status.as_str(), false)
        };
        egui::Panel::bottom("connection-status")
            .frame(
                egui::Frame::new()
                    .fill(style::MANTLE)
                    .inner_margin(egui::Margin::symmetric(20, 8)),
            )
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if style::action(ui, '\u{f011}', "Quit", true, true).clicked() {
                        window.quit();
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        style::status(ui, text, error);
                    });
                });
            });
        egui::CentralPanel::no_frame()
            .frame(egui::Frame::new().fill(BASE).inner_margin(20))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        style::wordmark(ui);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if style::icon_action(ui, '\u{f05a}', "About ClipWire").clicked() {
                                self.about_open = true;
                            }
                        });
                    });
                    ui.add_space(GAP);
                    self.mode_ui(ui);
                    if let Some(role) = self.role {
                        ui.add_space(GAP);
                        match role {
                            Role::Server => self.server_ui(ui),
                            Role::Client => surface(ui, |ui| self.client_ui(ui)),
                        }
                    }
                });
            });
        if self.reset_dialog {
            self.show_reset_dialog(ui.ctx());
        } else if self.approval.is_some() {
            self.about_open = false;
            self.pairing_dialog(ui.ctx());
        } else if self.revoke.is_some() {
            self.revoke_dialog(ui.ctx());
        } else if self.about_open {
            self.about_dialog(ui.ctx(), about_artwork);
        }
    }
}

impl App {
    fn mode_ui(&mut self, ui: &mut egui::Ui) {
        surface(ui, |ui| {
            ui.horizontal(|ui| {
                section(ui, '\u{f013}', "Device Mode");
                if self.role.is_some() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if style::action(ui, '\u{f014}', "Reset", self.cleanup.is_none(), true)
                            .clicked()
                        {
                            self.reset_dialog = true;
                        }
                    });
                }
            });
            let mut server = self
                .role
                .map_or(self.first_server, |role| matches!(role, Role::Server));
            let changed = ui
                .add_enabled_ui(self.job.is_none(), |ui| {
                    ui.horizontal(|ui| {
                        style::mode_label(ui, "Client", !server);
                        let changed = style::mode_switch(ui, &mut server)
                            .on_disabled_hover_text("Stop the current session to switch modes.")
                            .changed();
                        style::mode_label(ui, "Server", server);
                        changed
                    })
                    .inner
                })
                .inner;
            if self.role.is_none() {
                self.first_server = server;
                ui.label(if server {
                    "Listen for paired devices."
                } else {
                    "Pair with a ClipWire server."
                });
                if ui.button("Continue").clicked() {
                    self.choose(if server { Role::Server } else { Role::Client });
                }
            } else if changed {
                self.choose(if server { Role::Server } else { Role::Client });
            }
        });
    }

    fn server_ui(&mut self, ui: &mut egui::Ui) {
        surface(ui, |ui| {
            section(ui, '\u{f233}', "Server Configuration");
            ui.add_enabled_ui(self.job.is_none(), |ui| {
                ui.label("Listen address");
                egui::ComboBox::from_id_salt("listen-address")
                    .selected_text(
                        self.addresses
                            .iter()
                            .find(|(ip, _)| *ip == self.listen_ip)
                            .map_or_else(|| self.listen_ip.to_string(), |(_, label)| label.clone()),
                    )
                    .show_ui(ui, |ui| {
                        for (ip, label) in &self.addresses {
                            ui.selectable_value(&mut self.listen_ip, *ip, label);
                        }
                    });
                if ui.small_button("Refresh addresses").clicked() {
                    self.addresses = listen_addresses();
                }
                ui.horizontal(|ui| {
                    let label = ui.label("Port");
                    ui.add(egui::TextEdit::singleline(&mut self.listen_port).desired_width(100.0))
                        .labelled_by(label.id);
                });
            });
            let (label, icon, enabled) = match &self.job {
                Some(job) => ("Stop Server", '\u{f04d}', job.stop.is_some()),
                None => ("Start Server", '\u{f04b}', true),
            };
            if style::action(ui, icon, label, enabled, false).clicked() {
                if self.job.is_some() {
                    self.stop_job();
                } else {
                    self.start_server();
                }
            }
        });
        if self.job.is_none() {
            ui.add_space(GAP);
            surface(ui, |ui| {
                section(ui, '\u{f0ac}', "Paired Clients");
                if self.clients.is_empty() {
                    ui.label("No paired clients.");
                }
                for (id, address) in &self.clients {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "{} · {}",
                            address.as_deref().unwrap_or("Unknown address"),
                            &id[..12]
                        ));
                        if ui.button("Revoke").clicked() {
                            self.revoke = Some(id.clone());
                        }
                    });
                }
            });
        }
    }

    fn client_ui(&mut self, ui: &mut egui::Ui) {
        section(ui, '\u{f0ac}', "Server Connection");
        if let Some((address, id)) = &self.paired {
            ui.label(format!("Paired server: {address}"));
            ui.label(format!("Client ID: {}", &id[..12]));
        }
        if self.paired.is_some() {
            if self.job.is_none() && ui.button("Connect").clicked() {
                self.load_client();
            }
            if ui
                .add_enabled(self.cleanup.is_none(), egui::Button::new("Remove Pairing"))
                .clicked()
            {
                self.request_cleanup(Cleanup::Forget);
            }
        } else {
            ui.add_enabled_ui(self.job.is_none(), |ui| {
                ui.label("Server IP address or hostname");
                ui.add(egui::TextEdit::singleline(&mut self.host).hint_text("192.168.1.42"));
                ui.label("Port");
                ui.add(egui::TextEdit::singleline(&mut self.client_port).desired_width(100.0));
                if ui.button("Pair").clicked() {
                    self.start_pairing();
                }
            });
            if self.job.as_ref().is_some_and(|job| job.stop.is_some())
                && ui.button("Cancel").clicked()
            {
                self.stop_job();
            }
        }
        if self.paired.is_some()
            && self.job.as_ref().is_some_and(|job| job.stop.is_some())
            && ui.button("Disconnect").clicked()
        {
            self.stop_job();
        }
    }

    fn about_dialog(&mut self, ctx: &egui::Context, artwork: &mut Option<egui::TextureHandle>) {
        if self
            .project_open
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            self.project_error = self
                .project_open
                .take()
                .is_some_and(|task| !self.runtime.block_on(task).unwrap_or(false));
        }
        if artwork.is_none() {
            if let Ok(logo) =
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/logo.png"))
            {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [logo.width as usize, logo.height as usize],
                    &logo.rgba,
                );
                *artwork = Some(ctx.load_texture(
                    "clipwire-about-logo",
                    image,
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
        let frame = egui::Frame::popup(&ctx.style_of(ctx.theme())).inner_margin(16);
        let modal = egui::Modal::new(egui::Id::new("about-clipwire"))
            .frame(frame)
            .show(ctx, |ui| {
                let available = ctx.content_rect().size();
                ui.set_width((available.x - 64.0).clamp(1.0, 360.0));
                section(ui, '\u{f05a}', "About ClipWire");
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .max_height((available.y - 120.0).max(1.0))
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            if let Some(artwork) = artwork {
                                let width = ui
                                    .available_width()
                                    .min((available.y - 240.0).clamp(96.0, 220.0));
                                let size = artwork.size_vec2();
                                ui.add(
                                    egui::Image::new((
                                        artwork.id(),
                                        egui::vec2(width, width * size.y / size.x),
                                    ))
                                    .alt_text("ClipWire logo"),
                                );
                            }
                            ui.label("Syncs the clipboard across machines over a TLS channel.");
                            ui.label(concat!("Version ", env!("CARGO_PKG_VERSION")));
                            ui.label("Maintained by Fred Junior");
                            ui.label("MIT License");
                            if self.project_error {
                                ui.colored_label(
                                    ui.visuals().error_fg_color,
                                    "Could not open the default browser.",
                                );
                            }
                        });
                    });
                ui.add_space(GAP);
                let buttons = |ui: &mut egui::Ui| {
                    if style::action(
                        ui,
                        '\u{f0ac}',
                        "Project page",
                        self.project_open.is_none(),
                        false,
                    )
                    .clicked()
                    {
                        self.project_error = false;
                        self.project_open = Some(self.runtime.spawn_blocking(|| {
                            std::process::Command::new("xdg-open")
                                .arg(PROJECT_PAGE)
                                .stdin(std::process::Stdio::null())
                                .stdout(std::process::Stdio::null())
                                .stderr(std::process::Stdio::null())
                                .status()
                                .is_ok_and(|status| status.success())
                        }));
                    }
                    style::action(ui, '\u{f00d}', "Close", true, false).clicked()
                };
                let width = style::action_width(ui, '\u{f0ac}', "Project page")
                    + style::action_width(ui, '\u{f00d}', "Close")
                    + ui.spacing().item_spacing.x;
                if width.ceil() <= ui.available_width() {
                    ui.vertical_centered(|ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(width.ceil(), 32.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            buttons,
                        )
                        .inner
                    })
                    .inner
                } else {
                    ui.horizontal_wrapped(buttons).inner
                }
            });
        self.about_open = !(modal.inner || modal.should_close());
    }

    fn show_reset_dialog(&mut self, ctx: &egui::Context) {
        let Some(role) = self.role else {
            return;
        };
        let (title, warning) = match role {
            Role::Server => ("Reset Server", "This stops the server and deletes its identity, settings, and all paired clients. Every client must pair again. Client-mode data on this device is kept."),
            Role::Client => ("Reset Client", "This disconnects the client and deletes its saved server and client settings. It does not revoke access on the server. Server-mode data on this device is kept."),
        };
        let modal = egui::Modal::new(egui::Id::new("reset-device-mode")).show(ctx, |ui| {
            ui.set_max_width((ctx.content_rect().width() - 64.0).clamp(220.0, 340.0));
            section(ui, '\u{f014}', title);
            ui.add(egui::Label::new(warning).wrap());
            ui.label("ClipWire will return to the device mode screen. This cannot be undone.");
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    Some(false)
                } else if style::action(ui, '\u{f014}', "Reset", true, true).clicked() {
                    Some(true)
                } else {
                    None
                }
            })
            .inner
        });
        if let Some(confirmed) = modal
            .inner
            .or_else(|| modal.should_close().then_some(false))
        {
            self.reset_dialog = false;
            if confirmed {
                self.request_cleanup(Cleanup::Reset(role));
            }
        }
    }

    fn pairing_dialog(&mut self, ctx: &egui::Context) {
        let Some(approval) = self.approval.as_ref() else {
            return;
        };
        let modal = egui::Modal::new(egui::Id::new("confirm-pairing")).show(ctx, |ui| {
            section(ui, '\u{f023}', "Confirm Pairing");
            ui.label(&approval.peer);
            ui.label("Confirm only if both devices show the same code.");
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(pairing::format_code(approval.code))
                        .size(28.0)
                        .strong()
                        .color(GREEN),
                )
            });
            ui.horizontal(|ui| {
                if ui.button("Yes").clicked() {
                    Some(true)
                } else if ui.button("No").clicked() {
                    Some(false)
                } else {
                    None
                }
            })
            .inner
        });
        if let Some(choice) = modal
            .inner
            .or_else(|| modal.should_close().then_some(false))
        {
            if let Some(approval) = self.approval.take() {
                let _ = approval.answer.send(choice);
            }
        }
    }

    fn revoke_dialog(&mut self, ctx: &egui::Context) {
        let Some(id) = self.revoke.as_ref() else {
            return;
        };
        let modal = egui::Modal::new(egui::Id::new("revoke-client")).show(ctx, |ui| {
            section(ui, '\u{f014}', "Revoke Client");
            ui.label(format!("Client {} will need to pair again.", &id[..12]));
            ui.horizontal(|ui| {
                if ui.button("Revoke").clicked() {
                    Some(true)
                } else if ui.button("Cancel").clicked() {
                    Some(false)
                } else {
                    None
                }
            })
            .inner
        });
        if let Some(choice) = modal
            .inner
            .or_else(|| modal.should_close().then_some(false))
        {
            if choice {
                self.error = self.state.revoke_client(id).err();
                self.refresh_clients();
            }
            self.revoke = None;
        }
    }
}

async fn sync_client(paired: Pairing, events: &Events) -> Result<(), String> {
    let clipboard: Arc<dyn clipboard::Clipboard> = Arc::from(clipboard::detect_backend()?);
    let mut retry = 1;
    loop {
        let _ = events.send(Event::Status(format!("Connecting to {}…", paired.address)));
        let error = match pairing::connect(&paired).await {
            Ok(stream) => {
                retry = 1;
                let _ = events.send(Event::Status(format!("Connected to {}", paired.address)));
                match client::run(stream, &*clipboard, |limited| {
                    let _ = events.send(Event::ClipboardLimit(limited));
                })
                .await
                {
                    Ok(()) => "Connection closed.".into(),
                    Err(error) => error,
                }
            }
            Err(error) if error == pairing::REJECTED || error == tls::PIN_MISMATCH => {
                return Err(error)
            }
            Err(error) => error,
        };
        let _ = events.send(Event::ClipboardLimit(false));
        let _ = events.send(Event::Status(format!("{error} Retrying in {retry}s…")));
        tokio::time::sleep(Duration::from_secs(retry)).await;
        retry = (retry * 2).min(30);
    }
}

fn listen_addresses() -> Vec<(IpAddr, String)> {
    let mut addresses = vec![
        ([0, 0, 0, 0].into(), "All IPv4 interfaces (0.0.0.0)".into()),
        (
            Ipv6Addr::UNSPECIFIED.into(),
            "All IPv6 interfaces (::)".into(),
        ),
    ];
    let mut interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    interfaces.sort_by_key(|iface| (iface.name != "tailscale0", iface.name.clone(), iface.ip()));
    for iface in interfaces {
        let ip = iface.ip();
        if matches!(ip, IpAddr::V6(ip) if ip.is_unicast_link_local())
            || addresses.iter().any(|(known, _)| *known == ip)
        {
            continue;
        }
        let label = if iface.name == "tailscale0" {
            "Tailscale"
        } else {
            &iface.name
        };
        addresses.push((ip, format!("{label} ({ip})")));
    }
    addresses
}

async fn bind_listener(address: SocketAddr) -> Result<TcpListener, String> {
    TcpListener::bind(address).await.map_err(|error| {
        if error.kind() == std::io::ErrorKind::AddrInUse {
            format!(
                "Port {} is already in use on {}. Choose another port.",
                address.port(),
                address.ip()
            )
        } else {
            format!("Cannot listen on {address}: {error}")
        }
    })
}

fn parse_port(value: &str) -> Result<u16, String> {
    value
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|&port| port != 0)
        .ok_or_else(|| "Enter a port between 1 and 65535.".into())
}

fn endpoint(host: &str, port: &str) -> Result<String, String> {
    let port = parse_port(port)?;
    let host = host.trim();
    let ip = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = ip.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, port).to_string());
    }
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return Err("Enter a server IP address or hostname without a port.".into());
    }
    Ok(format!("{host}:{port}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn server_start_reports_an_occupied_port_and_can_retry() {
        let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = occupied.local_addr().unwrap();
        let error = bind_listener(address).await.unwrap_err();
        assert_eq!(
            error,
            format!(
                "Port {} is already in use on 127.0.0.1. Choose another port.",
                address.port()
            )
        );
        drop(occupied);
        assert!(bind_listener(address).await.is_ok());
    }

    #[test]
    fn endpoint_uses_a_separate_port_for_hostnames_and_ip_addresses() {
        assert_eq!(
            endpoint("server.example", "8484").unwrap(),
            "server.example:8484"
        );
        assert_eq!(
            endpoint("[fd7a:115c:a1e0::1]", "9999").unwrap(),
            "[fd7a:115c:a1e0::1]:9999"
        );
        assert!(endpoint("100.64.0.1:8484", "8484").is_err());
        assert!(endpoint("100.64.0.1", "0").is_err());
    }
}
