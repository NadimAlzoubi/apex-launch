//! The page that connects a phone: a QR code, files and text in both
//! directions. The server behind it is `core_engine::phone`.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use core_engine::desk::name_of;
use core_engine::phone::{
    Asking, Device, Network, Obstacle, Phone, Received, Trust, addresses, obstacles_around, obstacles_here,
};
use core_engine::toolbox::Task;
use eframe::egui::{self, Key, Modifiers, Rect, Sense, Ui, pos2, vec2};

use crate::app::Launcher;
use crate::desk::{Purpose, edit_key};
use crate::desk_view::Weight;
use crate::edit::Edit;
use crate::i18n::{self, tr};
use crate::ink::{Ink, Side, Symbol};
use crate::panes::draw_switch;
use crate::phone_host::Program;
use crate::text::{Font, Style, sanitize};
use crate::theme;
use crate::view::{Look, draw_picture, draw_scrollbar, text_field, wheel_over};
use crate::win::host::Event;
use crate::win::{self, clipboard, shell};

const ROW: f32 = 34.0;
/// Looking for other networks, while the page is on screen.
const LOOK_EVERY: Duration = Duration::from_secs(2);
/// Time to scan the code before the network is asked why nobody comes.
const PATIENCE: Duration = Duration::from_secs(20);
/// Looking again whether a problem is solved: on this PC, and in the network.
const HERE_EVERY: Duration = Duration::from_secs(5);
const AROUND_EVERY: Duration = Duration::from_secs(45);
const CODE: f32 = 236.0;

fn wish(asking: &Asking) -> String {
    let name = sanitize(&asking.name);
    if asking.is_lasting {
        format!("“{name}” wants to be trusted")
    } else {
        format!("“{name}” wants to connect")
    }
}

/// What is wrong, and what helps.
fn explain(obstacle: &Obstacle) -> (String, &'static str) {
    const FIREWALL: &str = "Allow RustyDash once; Windows asks for your permission";
    let (title, help) = match obstacle {
        Obstacle::NoWay(name) => {
            let title = format!("No phone can be reached through “{}”", sanitize(name));
            return (title, "Choose the Wi-Fi below the code, or connect this PC to the Wi-Fi of the phone");
        }
        Obstacle::LocalBlocked(Some(name)) => {
            let title = format!("The local network is blocked, probably by “{}”", sanitize(name));
            return (
                title,
                "Allow the local network in the settings of this VPN, or turn it off for a moment",
            );
        }
        Obstacle::Vpn(name) => {
            let title = format!("A VPN is on: {}", sanitize(name));
            return (title, "If nothing else helps, turn it off for a moment");
        }
        Obstacle::LocalBlocked(None) => (
            "A program on this PC blocks the local network",
            "Look at the settings of your VPN or security program",
        ),
        Obstacle::FirewallClosed => ("The Windows firewall does not let phones in yet", FIREWALL),
        Obstacle::FirewallBlocks => ("The Windows firewall blocks RustyDash", FIREWALL),
        Obstacle::FirewallBlocksAll => (
            "The Windows firewall blocks all incoming connections",
            "Windows Security, Firewall and network protection, your network: turn off blocking of all incoming connections",
        ),
        Obstacle::Apart { is_wireless: true } => (
            "No other device answers in this network",
            "The phone is in another network, or this Wi-Fi keeps its devices apart. Connect this PC to the router with a cable, use the hotspot of the phone, or turn off “AP isolation” in the router",
        ),
        Obstacle::Apart { is_wireless: false } => (
            "No other device answers in this network",
            "The phone is in another network, or the router keeps Wi-Fi and cable apart. Connect both to the same router, or turn off “AP isolation” in it",
        ),
        Obstacle::Weak => ("The Wi-Fi of this PC is weak", "Move closer to the router, or use a cable"),
    };
    (title.into(), help)
}

/// Looks for reasons as long as no phone is connected.
struct Check {
    /// When the code was made, or the phone was last seen.
    since: Instant,
    here: Vec<Obstacle>,
    around: Vec<Obstacle>,
    /// The last time of each, and whether it is still at it.
    here_at: Option<Instant>,
    around_at: Option<Instant>,
    is_looking_here: bool,
    is_looking_around: bool,
    /// The user wants to know, also that nothing is wrong.
    is_asked: bool,
}

impl Check {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            here: Vec::new(),
            around: Vec::new(),
            here_at: None,
            around_at: None,
            is_looking_here: false,
            is_looking_around: false,
            is_asked: false,
        }
    }

    /// Whether to look on this PC now, and whether to ask the network.
    fn due(&self, now: Instant) -> (bool, bool) {
        let is_older = |at: Option<Instant>, age| at.is_none_or(|at| now.duration_since(at) >= age);
        let here = !self.is_looking_here && is_older(self.here_at, HERE_EVERY);
        // Asked once; and again only to see whether a problem is solved.
        let is_wanted = match self.around_at {
            None => self.is_asked || now.duration_since(self.since) >= PATIENCE,
            at => self.around.iter().any(Obstacle::is_serious) && is_older(at, AROUND_EVERY),
        };
        (here, !self.is_looking_around && is_wanted)
    }

    /// The worst first.
    fn found(&self) -> Vec<&Obstacle> {
        let (mut all, others): (Vec<_>, Vec<_>) =
            self.here.iter().chain(&self.around).partition(|o| o.is_serious());
        all.extend(others);
        all
    }

    fn is_fine(&self) -> bool {
        self.is_asked && self.around_at.is_some() && !self.found().iter().any(|o| o.is_serious())
    }
}

/// Whether a new code is needed, now that this PC has these addresses. After a
/// pause the user decides, but not when there was no network at all.
fn is_lost(code: Option<Ipv4Addr>, has_failed: bool, places: &[(Ipv4Addr, String)]) -> bool {
    match code {
        Some(code) => places.iter().all(|(address, _)| *address != code),
        None => has_failed,
    }
}

fn trust() -> Trust {
    Trust::new(win::data_dir().join("phones.toml"))
}

pub struct Link {
    server: Option<Arc<Phone>>,
    /// Why there is no code.
    trouble: Option<String>,
    /// Where the code leads to.
    network: Option<Network>,
    places: Vec<(Ipv4Addr, String)>,
    looked: Instant,
    check: Check,
    files: Vec<PathBuf>,
    text: Edit,
    /// The password for other phones, while it is being typed.
    password: Option<Edit>,
    /// Text of several lines, which the field cannot show.
    whole: Option<String>,
    /// The phone showed the screen when we last looked.
    was_watched: bool,
    /// The phone that waits for an answer, when we last looked.
    asking: Option<Asking>,
    scroll: f32,
}

impl Launcher {
    /// At the start of the program: phones that are trusted may come at any time.
    pub(crate) fn wait_for_phones(&mut self, ctx: &egui::Context) {
        if trust().is_used()
            && let Err(e) = self.prepare_phones(ctx)
        {
            win::log(&e);
        }
    }

    fn prepare_phones(&mut self, ctx: &egui::Context) -> Result<Arc<Phone>, String> {
        if let Some(phones) = &self.phones {
            return Ok(phones.clone());
        }
        let inbox = shell::downloads().ok_or("The Downloads folder was not found")?.join("RustyDash");
        let (reports, wake) = (self.reports.clone(), ctx.clone());
        let program = Program::new(
            self.shared.clone(),
            self.folder.library(),
            #[cfg(feature = "tool-download")]
            self.downloads.clone(),
            move || {
                let _ = reports.send(Event::PhoneNews);
                wake.request_repaint();
            },
        );
        let phones = Arc::new(Phone::new(inbox, i18n::is_arabic(), trust(), Box::new(program))?);
        self.phones = Some(phones.clone());
        Ok(phones)
    }

    pub(crate) fn open_phone(&mut self, ctx: &egui::Context, files: Vec<PathBuf>) {
        self.menu = None;
        if self.phone.is_none() {
            self.phone = Some(Link {
                server: None,
                trouble: None,
                network: None,
                places: Vec::new(),
                looked: Instant::now(),
                check: Check::new(),
                files: Vec::new(),
                text: Edit::default(),
                password: None,
                whole: None,
                was_watched: false,
                asking: None,
                scroll: 0.0,
            });
            self.serve_phone(ctx, None);
        }
        self.offer_files(files);
    }

    pub(crate) fn open_remote(&mut self, ctx: &egui::Context) {
        self.open_phone(ctx, Vec::new());
        if let Some(Link { server: Some(server), .. }) = &self.phone {
            server.set_remote(true);
        }
    }

    /// Make a code, also a new one for another network or after a pause.
    fn serve_phone(&mut self, ctx: &egui::Context, address: Option<Ipv4Addr>) {
        let places = addresses();
        let address = address.or(places.first().map(|p| p.0));
        let server = self.prepare_phones(ctx);
        let Some(link) = &mut self.phone else { return };
        link.places = places;
        link.check = Check::new();
        link.was_watched = false;
        link.network = None;
        let opened = server.and_then(|server| {
            let address = address.ok_or("This computer is not connected to a network")?;
            let was_remote = server.is_remote();
            server.open(address)?;
            server.set_remote(was_remote);
            link.network = server.trust().network(address);
            Ok(server)
        });
        match opened {
            Ok(server) => (link.server, link.trouble) = (Some(server), None),
            Err(why) => link.trouble = Some(why),
        }
        link.share();
    }

    /// A code for an address that is gone leads nowhere: make a new one.
    fn follow_network(&mut self, ctx: &egui::Context) {
        let Some(link) = self.phone.as_mut().filter(|l| l.looked.elapsed() >= LOOK_EVERY) else { return };
        link.looked = Instant::now();
        let places = addresses();
        if places == link.places {
            return;
        }
        let code = link.server.as_ref().and_then(|s| s.code()).map(|c| c.address);
        let is_lost = is_lost(code, link.trouble.is_some(), &places);
        link.places = places;
        if is_lost {
            self.serve_phone(ctx, None);
        }
    }

    /// Find out what may keep the phone away, before anybody has to ask.
    fn check_way(&mut self, ctx: &egui::Context) {
        let Some(link) = &mut self.phone else { return };
        let Some(server) = &link.server else { return };
        let Some(code) = server.code() else { return };
        if server.is_connected() {
            link.check = Check::new();
            return;
        }
        let (here, around) = link.check.due(Instant::now());
        link.check.is_looking_here |= here;
        link.check.is_looking_around |= around;
        let address = code.address;
        let look = |is_around: bool, look: fn(Ipv4Addr) -> Vec<Obstacle>| {
            let (reports, wake) = (self.reports.clone(), ctx.clone());
            std::thread::spawn(move || {
                let found = look(address);
                let _ = reports.send(Event::PhoneCheck { address, is_around, found });
                wake.request_repaint();
            });
        };
        if here {
            look(false, obstacles_here);
        }
        if around {
            look(true, obstacles_around);
        }
    }

    pub(crate) fn phone_check(&mut self, address: Ipv4Addr, is_around: bool, found: Vec<Obstacle>) {
        let Some(link) = &mut self.phone else { return };
        // The code may lead somewhere else by now.
        if link.server.as_ref().and_then(|s| s.code()).is_none_or(|c| c.address != address) {
            return;
        }
        let (check, now) = (&mut link.check, Some(Instant::now()));
        if is_around {
            (check.around, check.around_at, check.is_looking_around) = (found, now, false);
        } else {
            (check.here, check.here_at, check.is_looking_here) = (found, now, false);
        }
    }

    pub(crate) fn offer_files(&mut self, files: Vec<PathBuf>) {
        let Some(link) = &mut self.phone else { return };
        let mut folders = false;
        for file in files {
            if file.is_dir() {
                folders = true;
            } else if !link.files.contains(&file) {
                link.files.push(file);
            }
        }
        link.share();
        if folders {
            self.set_notice("Only files can be sent, not folders");
        }
    }

    pub(crate) fn phone_news(&mut self, ctx: &egui::Context) {
        let Some(server) = self.phones.clone() else { return };
        let asking = server.asking();
        if let Some(link) = &mut self.phone
            && link.asking != asking
        {
            link.asking.clone_from(&asking);
            if let Some(asking) = asking {
                link.scroll = 0.0;
                self.tell(wish(&asking));
            }
        }
        if let Some(link) = &mut self.phone {
            let is_watched = server.is_watched();
            if std::mem::replace(&mut link.was_watched, is_watched) != is_watched && is_watched {
                // Our window would cover what the phone wants to see.
                self.host.inform(&tr("The phone shows this screen now. Open RustyDash to end it"));
                if self.visible {
                    self.hide(ctx);
                }
                return;
            }
        }
        match server.take_news() {
            Some(Received::File(path)) => self.tell(format!("Received {}", name_of(&path))),
            Some(Received::Text(_)) => self.tell("Text from the phone has arrived".into()),
            None => {}
        }
    }

    pub(crate) fn phone_text(&mut self, text: &str) {
        if let Some(link) = &mut self.phone {
            if let Some(password) = &mut link.password {
                password.insert(text);
                return;
            }
            link.text.insert(text);
            link.whole = None;
            link.share();
        }
    }

    pub(crate) fn phone_key(&mut self, ctx: &egui::Context, key: Key, repeat: bool, modifiers: Modifiers) {
        let Some(link) = &mut self.phone else { return };
        if let Some(password) = &mut link.password {
            match key {
                Key::Escape if !repeat => link.password = None,
                Key::Enter if !repeat => self.save_phone_password(),
                Key::V if modifiers.ctrl => {
                    let text = clipboard::text(self.host.window()).unwrap_or_default();
                    password.insert(text.lines().next().unwrap_or_default());
                }
                // A password is not copied from here.
                Key::C | Key::X if modifiers.ctrl => {}
                _ => {
                    edit_key(password, key, modifiers);
                }
            }
            return;
        }
        match key {
            Key::Escape if !repeat => self.phone = None,
            Key::Enter if !repeat && !matches!(&link.server, Some(s) if s.code().is_some()) => {
                self.serve_phone(ctx, None);
            }
            Key::O if modifiers.ctrl && !repeat => self.choose_files(ctx, Purpose::Phone),
            Key::V if modifiers.ctrl => {
                let files = clipboard::files(self.host.window());
                if !files.is_empty() {
                    return self.offer_files(files);
                }
                let Some(text) = clipboard::text(self.host.window()) else { return };
                let text = &text[..text.floor_char_boundary(200_000)];
                let is_new =
                    link.text.text().is_empty() || link.text.selected().len() == link.text.text().len();
                link.text.insert(&text[..text.floor_char_boundary(4000)]);
                link.whole = is_new.then(|| text.to_owned());
                link.share();
            }
            Key::C if modifiers.ctrl && !link.text.selected().is_empty() => {
                let text = link.text.selected().to_owned();
                self.copy(&text, "Copied");
            }
            _ => {
                if edit_key(&mut link.text, key, modifiers).1 {
                    link.whole = None;
                    link.share();
                }
            }
        }
    }

    pub(crate) fn draw_phone(&mut self, ui: &Ui, ink: &Ink, top: Rect, body: Rect) {
        let back = pos2(top.left() + theme::PADDING + 8.0, top.center().y);
        let is_left = self.symbol_button(ui, ink, back, Symbol::Back, false, "Back");
        let end = pos2(top.right() - theme::PADDING, back.y);
        let (left, add) = self.button(ui, ink, end, "Add files…", Weight::Main, "phone add");
        let at = pos2(back.x + 26.0, back.y);
        let style = Style::new(18.0, self.theme.text).font(Font::Semibold);
        self.text.write(ink, at, Side::Start, &tr("Connect a phone"), style, left - at.x - 8.0, None);

        self.follow_network(ui.ctx());
        self.check_way(ui.ctx());
        // Taken out while it is drawn, so that everything else stays usable.
        let Some(mut link) = self.phone.take() else { return };
        let column = Rect::from_min_size(body.min, vec2(CODE + 2.0 * theme::PADDING, body.height()));
        let mut restart = None;
        let mut check = false;
        self.draw_code(ui, ink, column, &link, &mut restart, &mut check);
        let edge = Rect::from_min_size(pos2(column.right(), body.top()), vec2(1.0, body.height()));
        ink.fill(edge, 0, self.theme.hairline);
        let area = Rect::from_min_max(pos2(column.right() + 1.0, body.top()), body.max);
        let open = self.draw_exchange(ui, ink, area, &mut link);
        if !is_left {
            self.phone = Some(link);
        }
        if add {
            self.choose_files(ui.ctx(), Purpose::Phone);
        }
        if let Some(address) = restart {
            self.serve_phone(ui.ctx(), address);
        }
        if check && let Some(link) = &mut self.phone {
            (link.check.is_asked, link.check.around_at, link.scroll) = (true, None, 0.0);
            self.check_way(ui.ctx());
        }
        match open {
            Some(Received::File(path)) => self.open_output(path, false),
            Some(Received::Text(text)) => {
                self.copy(&text, "Copied");
            }
            None => {}
        }
    }

    fn draw_code(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        column: Rect,
        link: &Link,
        restart: &mut Option<Option<Ipv4Addr>>,
        check: &mut bool,
    ) {
        let side = CODE.min(column.height() - 150.0).max(150.0);
        let place =
            Rect::from_min_size(pos2(column.center().x - side / 2.0, column.top() + 16.0), vec2(side, side));
        let mut y = place.bottom() + 20.0;
        let running = link.server.as_ref().and_then(|s| Some((s, s.code()?)));
        let scale = ink.painter.pixels_per_point();
        let lines = |this: &mut Self, text: &str, style: Style, y: &mut f32| {
            for line in this.text.wrap(&sanitize(&tr(text)), style, scale, column.width() - 32.0, 3) {
                let at = pos2(column.center().x, *y);
                this.text.write(ink, at, Side::Middle, &line, style, column.width() - 28.0, None);
                *y += 19.0;
            }
        };
        let Some((server, code)) = running else {
            ink.frame(place, 8, self.theme.hover, self.theme.key_border);
            let closed = link.server.as_ref().and_then(|s| s.closed());
            let why = link.trouble.as_deref().or(closed.as_deref());
            let why = why.unwrap_or("Closed after 15 minutes without a phone");
            let mut middle = place.center().y - 24.0;
            lines(self, why, Style::new(13.0, self.theme.muted), &mut middle);
            let (_, clicked) = self.button(
                ui,
                ink,
                pos2(column.center().x + 50.0, y + 6.0),
                "Connect again",
                Weight::Main,
                "again",
            );
            if clicked {
                *restart = Some(None);
            }
            return;
        };
        draw_picture(&ink.painter, ink.rect(place), &code.picture);
        if server.is_watched() {
            let style = Style::new(14.0, self.theme.good).font(Font::Semibold);
            lines(self, "The phone shows this screen", style, &mut y);
        } else if server.is_connected() {
            lines(
                self,
                "The phone is connected",
                Style::new(14.0, self.theme.good).font(Font::Semibold),
                &mut y,
            );
        } else {
            let style = Style::new(14.0, self.theme.text).font(Font::Semibold);
            lines(self, "Scan this with the phone's camera", style, &mut y);
            lines(
                self,
                "Phone and computer must be on the same Wi-Fi",
                Style::new(12.0, self.theme.muted),
                &mut y,
            );
        }
        // Notices when the phone goes away.
        ui.ctx().request_repaint_after(LOOK_EVERY);
        y += 8.0;
        if link.places.len() > 1 {
            for (index, (address, name)) in link.places.iter().take(4).enumerate() {
                let row = Rect::from_min_size(
                    pos2(column.left() + 14.0, y - 11.0),
                    vec2(column.width() - 28.0, 22.0),
                );
                if row.bottom() > column.bottom() - 34.0 {
                    break;
                }
                let hit = ink.interact(ui, row, ui.scope_id().with(("place", index)), Sense::click());
                let is_current = *address == code.address;
                if is_current {
                    ink.fill(row, 6, self.theme.selected);
                } else if hit.hovered() {
                    ink.fill(row, 6, self.theme.hover);
                }
                let style = Style::new(12.0, if is_current { self.theme.text } else { self.theme.muted });
                let label = format!("{} · {address}", sanitize(name));
                self.text.write(ink, row.center(), Side::Middle, &label, style, row.width() - 12.0, None);
                if hit.clicked() && !is_current {
                    *restart = Some(Some(*address));
                }
                y += 24.0;
            }
        }
        if !server.is_connected() {
            let style = Style::new(12.0, self.theme.accent);
            let is_busy = link.check.is_asked && link.check.is_looking_around;
            let label = tr(if is_busy { "Checking the network…" } else { "The page does not open?" });
            let at = pos2(column.center().x, column.bottom() - 18.0);
            let width = self.text.write(ink, at, Side::Middle, &label, style, column.width() - 28.0, None);
            let place = Rect::from_center_size(at, vec2(width + 12.0, 24.0));
            if ink.interact(ui, place, ui.scope_id().with("check"), Sense::click()).clicked() {
                *check = true;
            }
        }
    }

    /// Files and text; returns what was clicked of the things received.
    fn draw_exchange(&mut self, ui: &Ui, ink: &Ink, area: Rect, link: &mut Link) -> Option<Received> {
        let frame = ink;
        let ink = &ink.clip(area);
        link.scroll -= wheel_over(ui, ink.rect(area));
        let start = area.top() + 10.0 - link.scroll;
        let mut y = start;
        let (left, width) = (area.left() + theme::PADDING, area.width() - 2.0 * theme::PADDING);
        let heading = |this: &mut Self, y: &mut f32, text: &str| {
            let style = Style::new(12.0, this.theme.faint).font(Font::Semibold);
            this.text.write(ink, pos2(left, *y + 10.0), Side::Start, &tr(text), style, width, None);
            *y += 26.0;
        };
        let note = |this: &mut Self, y: &mut f32, text: &str| {
            let style = Style::new(13.0, this.theme.muted);
            this.text.write(ink, pos2(left, *y + 12.0), Side::Start, &tr(text), style, width, None);
            *y += 28.0;
        };
        let row_at = |y: f32| Rect::from_min_size(pos2(area.left() + 8.0, y), vec2(area.width() - 16.0, ROW));

        y = self.draw_asking(ui, ink, area, y, link);
        y = self.draw_obstacles(ui, ink, area, y, link);
        if let Some(server) = link.server.clone() {
            let row_at =
                |y: f32| Rect::from_min_size(pos2(area.left() + 8.0, y), vec2(area.width() - 16.0, 44.0));
            let is_on = server.is_remote();
            let label = tr("See and control this PC from the phone");
            let tip = "The phone sees every window and can tap and type";
            if self.switch_row(ui, ink, (area, row_at(y)), &label, tip, is_on) {
                server.set_remote(!is_on);
            }
            y += 46.0;
            let is_on = self.config.phone_search;
            let label = tr("Find files of this PC from the phone");
            let tip = "The phone can find, play and copy indexed files, but not change them";
            if self.switch_row(ui, ink, (area, row_at(y)), &label, tip, is_on) {
                self.save_settings(ui.ctx(), |config| config.phone_search = !is_on);
            }
            y += 46.0;
            let browses = self.config.phone_browse;
            let label = tr("Show all drives and folders on the phone");
            let tip =
                "The phone can open and copy your files, but not change them. Passwords and keys stay here";
            if self.switch_row(ui, ink, (area, row_at(y)), &label, tip, browses) {
                self.save_settings(ui.ctx(), |config| config.phone_browse = !browses);
            }
            y += 46.0;
            if browses {
                let is_on = self.config.phone_change;
                let label = tr("Change files from the phone");
                let tip = "Copy, move, rename, delete to the Recycle Bin, and open on this PC";
                if self.switch_row(ui, ink, (area, row_at(y)), &label, tip, is_on) {
                    self.save_settings(ui.ctx(), |config| config.phone_change = !is_on);
                }
                y += 46.0;
            }
            y = self.draw_password(ui, ink, area, y, link, &server);
            y = self.draw_trust(ui, ink, area, y, &server, link.network.as_ref()) + 14.0;
        }
        heading(self, &mut y, "Text for the phone");
        let field = Rect::from_min_size(pos2(left, y), vec2(width, 32.0));
        ink.frame(field, 7, self.theme.hover, self.theme.accent.gamma_multiply(0.7));
        let id = ui.scope_id().with("phone text");
        let hint = "Type or paste; it appears on the phone";
        let focused = link.password.is_none();
        let look = Look { size: 14.0, color: self.theme.text, hint, focused, secret: false, id };
        text_field(
            &mut self.text,
            &self.theme,
            ui,
            ink,
            field.shrink2(vec2(9.0, 1.0)),
            &mut link.text,
            &look,
        );
        y += 48.0;

        heading(self, &mut y, "Files for the phone");
        let mut remove = None;
        for (index, file) in link.files.iter().enumerate() {
            let row = row_at(y);
            y += ROW;
            if row.intersects(area) {
                self.draw_file(ui, ink, row, file, row.width() - 70.0, index);
                let at = pos2(row.right() - 18.0, row.center().y);
                if area.contains(at)
                    && self.row_button(ui, ink, at, Symbol::Cross, "Remove from the list", index)
                {
                    remove = Some(index);
                }
            }
        }
        if link.files.is_empty() {
            note(self, &mut y, "Add files, drop them here, or paste them");
        }
        if let Some(index) = remove {
            link.files.remove(index);
            link.share();
        }
        y += 14.0;

        heading(self, &mut y, "From the phone");
        let received = link.server.as_ref().map(|s| s.received()).unwrap_or_default();
        if received.is_empty() {
            note(self, &mut y, "Photos, scans, files and text arrive here");
        }
        let mut chosen = None;
        for (index, item) in received.into_iter().enumerate().rev() {
            let row = row_at(y);
            y += ROW;
            if !row.intersects(area) {
                continue;
            }
            let clicked = match &item {
                Received::File(path) => {
                    self.draw_file(ui, ink, row, path, row.width() - 40.0, 10_000 + index)
                }
                Received::Text(text) => {
                    let id = ui.scope_id().with(("text", index));
                    let hit = ink.interact(ui, row.intersect(area), id, Sense::click());
                    if hit.hovered() {
                        self.tip = Some("Click to copy the text");
                        ink.fill(row.shrink2(vec2(0.0, 1.0)), 8, self.theme.hover);
                    }
                    let style = Style::new(14.0, self.theme.text);
                    let at = pos2(row.left() + 14.0, row.center().y);
                    self.text.write(ink, at, Side::Start, &sanitize(text), style, row.width() - 28.0, None);
                    hit.clicked()
                }
            };
            if clicked {
                chosen = Some(item);
            }
        }
        if let Some(server) = &link.server
            && chosen.is_none()
            && server.received().iter().any(|r| matches!(r, Received::File(_)))
        {
            y += 8.0;
            let inbox = server.inbox();
            let end = pos2(area.right() - theme::PADDING, y + 16.0);
            if self.button(ui, ink, end, "Open the folder", Weight::Plain, "inbox").1 {
                chosen = Some(Received::File(inbox));
            }
            y += 36.0;
        }
        let content = y - start + 20.0;
        link.scroll = link.scroll.clamp(0.0, (content - area.height()).max(0.0));
        draw_scrollbar(frame, area, link.scroll, content, self.theme.key_border);
        chosen
    }

    /// What phones are asked for that have the code but are not trusted; returns
    /// where the next thing goes.
    fn draw_password(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        area: Rect,
        y: f32,
        link: &mut Link,
        server: &Phone,
    ) -> f32 {
        let row = Rect::from_min_size(pos2(area.left() + 8.0, y), vec2(area.width() - 16.0, 44.0));
        let (at, end) = (pos2(row.left() + 14.0, row.center().y), pos2(row.right() - 12.0, row.center().y));
        if let Some(password) = &mut link.password {
            let (left, save) = self.button(ui, ink, end, "Save", Weight::Main, "password save");
            let end = pos2(left - 8.0, end.y);
            let (left, cancel) = self.button(ui, ink, end, "Cancel", Weight::Plain, "password cancel");
            let field = Rect::from_min_max(pos2(at.x, y + 6.0), pos2(left - 10.0, y + 38.0));
            ink.frame(field, 7, self.theme.hover, self.theme.accent.gamma_multiply(0.7));
            let id = ui.scope_id().with("phone password");
            let hint = "At least 6 characters";
            let look = Look { size: 14.0, color: self.theme.text, hint, focused: true, secret: true, id };
            let place = field.shrink2(vec2(9.0, 1.0));
            text_field(&mut self.text, &self.theme, ui, ink, place, password, &look);
            if cancel {
                link.password = None;
            } else if save {
                self.keep_password(server, link);
            }
            return y + 46.0;
        }
        let is_set = server.trust().has_password();
        let hit = ink.interact(ui, row.intersect(area), ui.scope_id().with("password row"), Sense::hover());
        if hit.hovered() {
            self.tip = Some(if is_set {
                "Whoever has the code must also know the password. Trusted phones need neither"
            } else {
                "Without a password, you allow every phone here that is not trusted"
            });
        }
        let label = if is_set { "Change" } else { "Set a password…" };
        let (mut left, change) = self.button(ui, ink, end, label, Weight::Plain, "password set");
        if is_set {
            let end = pos2(left - 8.0, end.y);
            let removed = self.button(ui, ink, end, "Remove", Weight::Plain, "password remove");
            left = removed.0;
            if removed.1
                && let Err(why) = server.set_password(None)
            {
                self.set_notice(why);
            }
        }
        if change {
            link.password = Some(Edit::default());
        }
        let style = Style::new(14.0, self.theme.text);
        let label =
            tr(if is_set { "Other phones need the password" } else { "Ask me before a phone connects" });
        self.text.write(ink, at, Side::Start, &label, style, left - at.x - 10.0, None);
        y + 46.0
    }

    fn save_phone_password(&mut self) {
        let Some(mut link) = self.phone.take() else { return };
        if let Some(server) = link.server.clone() {
            self.keep_password(&server, &mut link);
        }
        self.phone = Some(link);
    }

    fn keep_password(&mut self, server: &Phone, link: &mut Link) {
        let Some(password) = &link.password else { return };
        match server.set_password(Some(password.text())) {
            Ok(()) => {
                link.password = None;
                self.tell("The password is set. There is a new code for it".into());
            }
            Err(why) => self.set_notice(why),
        }
    }

    /// A phone that wants to come in, or to come back without a code: only the
    /// user knows whether it is theirs.
    fn draw_asking(&mut self, ui: &Ui, ink: &Ink, area: Rect, y: f32, link: &Link) -> f32 {
        let Some((server, asking)) = link.server.as_ref().and_then(|s| Some((s, s.asking()?))) else {
            return y;
        };
        let card = Rect::from_min_size(pos2(area.left() + 8.0, y), vec2(area.width() - 16.0, 112.0));
        ink.frame(card, 9, self.theme.hover, self.theme.accent);
        let (left, width) = (card.left() + 14.0, card.width() - 28.0);
        let title = tr(&wish(&asking)).into_owned();
        let style = Style::new(13.5, self.theme.text).font(Font::Semibold);
        self.text.write(ink, pos2(left, y + 20.0), Side::Start, &title, style, width, None);
        let help = tr(&format!("Allow it only if your phone shows the number {}", asking.check)).into_owned();
        let style = Style::new(12.5, self.theme.muted);
        self.text.write(ink, pos2(left, y + 44.0), Side::Start, &help, style, width, None);
        let end = pos2(card.right() - 14.0, y + 82.0);
        let (next, yes) = self.button(ui, ink, end, "Allow", Weight::Main, "trust yes");
        let (_, no) =
            self.button(ui, ink, pos2(next - 10.0, end.y), "Do not allow", Weight::Plain, "trust no");
        if yes || no {
            server.answer(yes);
        }
        y + card.height() + 12.0
    }

    /// What may keep the phone away; returns where the next thing goes.
    fn draw_obstacles(&mut self, ui: &Ui, ink: &Ink, area: Rect, mut y: f32, link: &Link) -> f32 {
        let is_open = link.server.as_ref().is_some_and(|s| s.code().is_some() && !s.is_connected());
        if !is_open {
            return y;
        }
        let check = &link.check;
        let mut cards: Vec<(String, &str, bool, bool)> = Vec::new();
        if check.is_fine() {
            let help = "On the phone, check the name of the Wi-Fi and turn off VPN and mobile data";
            cards.push(("The network and the firewall of this PC look fine".into(), help, false, false));
        }
        for obstacle in check.found() {
            let (title, help) = explain(obstacle);
            let can_allow = matches!(obstacle, Obstacle::FirewallClosed | Obstacle::FirewallBlocks);
            cards.push((title, help, obstacle.is_serious(), can_allow));
        }
        let scale = ink.painter.pixels_per_point();
        for (title, help, is_serious, can_allow) in &cards {
            let style = Style::new(12.5, self.theme.muted);
            let place = (area.left() + 8.0, area.width() - 16.0);
            let button = if *can_allow { 96.0 } else { 0.0 };
            let width = place.1 - 28.0 - button;
            let lines = self.text.wrap(&tr(help), style, scale, width, 4);
            let height = 44.0 + 19.0 * lines.len() as f32;
            let card = Rect::from_min_size(pos2(place.0, y), vec2(place.1, height));
            let color = if *is_serious { self.theme.warning } else { self.theme.text };
            ink.frame(card, 9, self.theme.hover, self.theme.key_border);
            let at = pos2(card.left() + 14.0, y + 19.0);
            let head = Style::new(13.5, color).font(Font::Semibold);
            self.text.write(ink, at, Side::Start, &tr(title), head, width, None);
            for (index, line) in lines.iter().enumerate() {
                let at = pos2(at.x, y + 41.0 + 19.0 * index as f32);
                self.text.write(ink, at, Side::Start, line, style, width + 4.0, None);
            }
            if *can_allow {
                let end = pos2(card.right() - 12.0, card.center().y);
                if self.button(ui, ink, end, "Allow", Weight::Main, "allow phones").1 {
                    self.offer_task(ui.ctx(), Task::OpenFirewall);
                }
            }
            y += height + 8.0;
        }
        if cards.is_empty() { y } else { y + 4.0 }
    }

    /// A line with a switch; true when it was clicked.
    fn switch_row(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        (area, row): (Rect, Rect),
        label: &str,
        tip: &'static str,
        is_on: bool,
    ) -> bool {
        let hit = ink.interact(ui, row.intersect(area), ui.scope_id().with(tip), Sense::click());
        if is_on {
            ink.fill(row, 9, self.theme.selected);
        } else if hit.hovered() {
            ink.fill(row, 9, self.theme.hover);
        }
        if hit.hovered() {
            self.tip = Some(tip);
        }
        let at = pos2(row.left() + 14.0, row.center().y);
        let style = Style::new(14.0, self.theme.text);
        self.text.write(ink, at, Side::Start, label, style, row.width() - 80.0, None);
        draw_switch(ink, &self.theme, pos2(row.right() - 12.0, row.center().y), is_on);
        hit.clicked()
    }

    /// Trusted phones; returns where the next thing goes.
    fn draw_trust(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        area: Rect,
        mut y: f32,
        server: &Phone,
        network: Option<&Network>,
    ) -> f32 {
        let row_at = |y: f32, height: f32| {
            Rect::from_min_size(pos2(area.left() + 8.0, y), vec2(area.width() - 16.0, height))
        };
        let phones = server.trust().phones();
        let mut result = Ok(());
        let mut note = None;
        if let Some(network) = network {
            let is_on = server.trust().allows(network);
            let label = format!("Trusted phones in “{}”", sanitize(&network.name));
            let tip = "A phone opens this page from an icon, without a code, while this PC is on";
            if self.switch_row(ui, ink, (area, row_at(y, 44.0)), &tr(&label), tip, is_on) {
                result = server.set_allowed(network, !is_on);
            }
            y += 46.0;
            note = match server.trouble() {
                Some(why) if is_on => Some(why),
                _ if is_on && phones.is_empty() => {
                    Some("Scan the code, then tap “Trust this phone” there".into())
                }
                _ => None,
            };
        }
        if let Some(note) = note {
            let style = Style::new(13.0, self.theme.muted);
            let at = pos2(area.left() + 22.0, y + 12.0);
            self.text.write(ink, at, Side::Start, &tr(&note), style, area.width() - 44.0, None);
            y += 28.0;
        }
        for (index, phone) in phones.iter().enumerate() {
            let row = row_at(y, ROW);
            y += ROW;
            if row.intersects(area) && self.draw_device(ui, ink, (area, row), phone, 20_000 + index) {
                result = server.distrust(phone);
            }
        }
        if let Err(why) = result {
            self.set_notice(why);
        }
        y
    }

    /// True when it is no longer trusted.
    fn draw_device(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        (area, row): (Rect, Rect),
        phone: &Device,
        index: usize,
    ) -> bool {
        let at = pos2(row.left() + 14.0, row.center().y);
        let style = Style::new(14.0, self.theme.text);
        let width =
            self.text.write(ink, at, Side::Start, &sanitize(&phone.name), style, row.width() * 0.5, None);
        let used = tr(&format!("Last used {}", phone.seen)).into_owned();
        let style = Style::new(12.0, self.theme.muted);
        let at = pos2(at.x + width + 12.0, at.y);
        self.text.write(ink, at, Side::Start, &used, style, row.right() - 40.0 - at.x, None);
        let at = pos2(row.right() - 18.0, row.center().y);
        area.contains(at) && self.row_button(ui, ink, at, Symbol::Cross, "No longer trust this phone", index)
    }
}

impl Link {
    fn share(&self) {
        if let Some(server) = &self.server {
            server.offer(self.files.clone());
            server.set_text(self.whole.as_deref().unwrap_or(self.text.text()));
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if let Some(server) = &self.server {
            server.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_looked_for_in_time() {
        let mut check = Check::new();
        let later = |check: &Check, seconds| check.due(check.since + Duration::from_secs(seconds));
        // Time to scan the code first, unless the user asks.
        assert_eq!(later(&check, 1), (true, false));
        assert_eq!(later(&check, 20), (true, true));
        check.is_asked = true;
        assert_eq!(later(&check, 1), (true, true));
        (check.is_looking_here, check.is_looking_around) = (true, true);
        assert_eq!(later(&check, 30), (false, false));

        // Without a problem the network is left alone; with one, looked at again.
        (check.is_looking_here, check.is_looking_around) = (false, false);
        (check.here_at, check.around_at) = (Some(check.since), Some(check.since));
        check.around = vec![Obstacle::Vpn("VPN".into())];
        assert!(check.is_fine());
        assert_eq!((later(&check, 1), later(&check, 500)), ((false, false), (true, false)));
        check.around.push(Obstacle::Apart { is_wireless: true });
        assert!(!check.is_fine() && matches!(check.found()[0], Obstacle::Apart { .. }));
        assert_eq!((later(&check, 10).1, later(&check, 45).1), (false, true));
    }

    #[test]
    fn a_code_follows_the_network() {
        let (home, work) = (Ipv4Addr::new(192, 168, 1, 5), Ipv4Addr::new(10, 0, 0, 9));
        let at = |address| vec![(address, "Wi-Fi".to_owned())];
        assert!(!is_lost(Some(home), false, &at(home)));
        assert!(is_lost(Some(home), false, &at(work)) && is_lost(Some(home), false, &[]));
        // Closed after a while, or there was no network to make one for.
        assert!(!is_lost(None, false, &at(work)) && is_lost(None, true, &at(work)));
    }
}
