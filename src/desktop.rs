mod style;

use crate::state::{DesktopSettings, Pairing, Role, State, DEFAULT_PORT};
use crate::{client, clipboard, pairing, server, tls};
use eframe::egui::{self, ViewportCommand};
use ksni::blocking::TrayMethods;
use ksni::menu::{MenuItem, StandardItem};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use style::{section, surface, BASE, GAP, GREEN};
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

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

#[derive(Clone, Copy)]
enum TrayAction {
    Show,
    Hide,
    Quit,
}

struct Tray {
    commands: std::sync::mpsc::Sender<TrayAction>,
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
        let _ = self.commands.send(TrayAction::Show);
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        [
            ("Show ClipWire", TrayAction::Show),
            ("Hide ClipWire", TrayAction::Hide),
            ("Quit", TrayAction::Quit),
        ]
        .into_iter()
        .map(|(label, action)| {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |tray: &mut Self| {
                    let _ = tray.commands.send(action);
                }),
                ..Default::default()
            }
            .into()
        })
        .collect()
    }
}

pub fn run() -> Result<(), String> {
    let runtime = Runtime::new().map_err(|e| format!("Start application runtime: {e}"))?;
    let state = State::open()?;
    let settings = state.desktop_settings()?;
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .map_err(|e| format!("Decode ClipWire icon: {e}"))?;
    let (commands, actions) = std::sync::mpsc::channel();
    let tray = (Tray {
        commands,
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
    .spawn()
    .ok();
    let has_tray = tray.is_some();
    let output = eframe::run_native(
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
            Ok(Box::new(App::new(
                runtime, state, settings, actions, has_tray,
            )))
        }),
    )
    .map_err(|e| format!("Open ClipWire window: {e}"));
    if let Some(tray) = tray {
        tray.shutdown();
    }
    output
}

struct App {
    runtime: Runtime,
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
    forgetting: bool,
    status: String,
    error: Option<String>,
    tray_actions: std::sync::mpsc::Receiver<TrayAction>,
    has_tray: bool,
    quitting: bool,
}

impl App {
    fn new(
        runtime: Runtime,
        state: State,
        settings: Option<DesktopSettings>,
        tray_actions: std::sync::mpsc::Receiver<TrayAction>,
        has_tray: bool,
    ) -> Self {
        let listen = settings.map_or_else(
            || SocketAddr::from(([0, 0, 0, 0], DEFAULT_PORT)),
            |s| s.listen,
        );
        let mut app = Self {
            runtime,
            state,
            role: settings.map(|s| s.role),
            first_server: false,
            listen_ip: listen.ip(),
            listen_port: listen.port().to_string(),
            addresses: listen_addresses(),
            host: String::new(),
            client_port: DEFAULT_PORT.to_string(),
            paired: None,
            clients: Vec::new(),
            revoke: None,
            job: None,
            approval: None,
            waiting: false,
            forgetting: false,
            status: String::new(),
            error: None,
            tray_actions,
            has_tray,
            quitting: false,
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
        self.waiting = false;
        self.job = Some(Job {
            handle: task(outbox, stopped),
            stop: Some(stop),
            events,
        });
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
        let state = self.state.clone();
        let handle = self.runtime.handle().clone();
        self.status = "Starting server…".into();
        self.launch(move |events, stopped| {
            handle.spawn(async move {
                let clipboard = Arc::from(clipboard::detect_backend()?);
                let listener = TcpListener::bind(listen)
                    .await
                    .map_err(|e| format!("Listen on {listen}: {e}"))?;
                state.save_desktop_settings(DesktopSettings {
                    role: Role::Server,
                    listen,
                })?;
                let _ = events.send(Event::Status(format!("Listening on {listen}")));
                server::serve(
                    listener,
                    state,
                    clipboard,
                    move |code, peer| confirm(events.clone(), peer.ip().to_string(), code),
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
        let handle = self.runtime.handle().clone();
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
        let handle = self.runtime.handle().clone();
        self.status = "Requesting pairing…".into();
        self.launch(move |events, mut stopped| handle.spawn(async move {
            tokio::select! {
                result = async {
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

    fn refresh_clients(&mut self) {
        match self.state.paired_clients() {
            Ok(clients) => self.clients = clients,
            Err(error) => self.error = Some(error),
        }
    }

    fn stop_and_quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        self.stop_job();
        ctx.request_repaint();
    }

    fn show(ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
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
                let listen = SocketAddr::new(
                    self.listen_ip,
                    self.listen_port.parse().unwrap_or(DEFAULT_PORT),
                );
                match self
                    .state
                    .save_desktop_settings(DesktopSettings { role, listen })
                {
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

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        ctx.request_repaint_after(UI_TICK);
        for action in self.tray_actions.try_iter().collect::<Vec<_>>() {
            match action {
                TrayAction::Show => Self::show(ctx),
                TrayAction::Hide => {
                    self.decline();
                    ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                }
                TrayAction::Quit => self.stop_and_quit(ctx),
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            self.decline();
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.has_tray {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            } else {
                self.stop_and_quit(ctx);
            }
        }
        if let Some(job) = &mut self.job {
            while let Ok(event) = job.events.try_recv() {
                match event {
                    Event::Status(status) => self.status = status,
                    Event::Approve(approval)
                        if job.stop.is_some() && !approval.answer.is_closed() =>
                    {
                        self.approval = Some(approval);
                        Self::show(ctx);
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
                if self.forgetting {
                    self.forgetting = false;
                    self.forget();
                }
            }
        }
        if self
            .approval
            .as_ref()
            .is_some_and(|approval| approval.answer.is_closed())
        {
            self.approval = None;
        }
        if self.quitting && self.job.is_none() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        BASE.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::CentralPanel::no_frame()
            .frame(egui::Frame::new().fill(BASE).inner_margin(20))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    style::wordmark(ui);
                    ui.add_space(GAP);
                    self.mode_ui(ui);
                    if let Some(role) = self.role {
                        ui.add_space(GAP);
                        match role {
                            Role::Server => self.server_ui(ui),
                            Role::Client => surface(ui, |ui| self.client_ui(ui)),
                        }
                    }
                    if let Some(error) = &self.error {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                });
            });
        self.pairing_dialog(ui.ctx());
        self.revoke_dialog(ui.ctx());
    }
}

impl App {
    fn mode_ui(&mut self, ui: &mut egui::Ui) {
        surface(ui, |ui| {
            section(ui, '\u{f013}', "Device Mode");
            let mut server = self
                .role
                .map_or(self.first_server, |role| matches!(role, Role::Server));
            let changed = ui
                .add_enabled_ui(self.job.is_none(), |ui| {
                    ui.horizontal(|ui| {
                        style::mode_label(ui, "Client", !server);
                        let changed = style::mode_switch(ui, &mut server).changed();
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
            } else if self.job.is_some() {
                ui.label("Stop the current session to switch modes.");
            }
        });
    }

    fn server_ui(&mut self, ui: &mut egui::Ui) {
        surface(ui, |ui| {
            section(ui, '\u{f233}', "Server Configuration");
            ui.label(&self.status);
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
                ui.label("Port");
                ui.add(egui::TextEdit::singleline(&mut self.listen_port).desired_width(100.0));
                if ui.button("Start Server").clicked() {
                    self.start_server();
                }
            });
            if let Some(job) = &self.job {
                if ui
                    .add_enabled(job.stop.is_some(), egui::Button::new("Stop Server"))
                    .clicked()
                {
                    self.stop_job();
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
        ui.label(&self.status);
        if self.waiting {
            ui.label("Waiting for server confirmation…");
        }
        if self.paired.is_some() {
            if self.job.is_none() && ui.button("Connect").clicked() {
                self.load_client();
            }
            if ui
                .add_enabled(!self.forgetting, egui::Button::new("Remove Pairing"))
                .clicked()
            {
                if self.job.is_some() {
                    self.forgetting = true;
                    self.stop_job();
                } else {
                    self.forget();
                }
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
                    egui::RichText::new(format!("{:08}", approval.code))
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
                match client::run(stream, clipboard.clone()).await {
                    Ok(()) => "Connection closed.".into(),
                    Err(error) => error,
                }
            }
            Err(error) if error == pairing::REJECTED || error == tls::PIN_MISMATCH => {
                return Err(error)
            }
            Err(error) => error,
        };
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
