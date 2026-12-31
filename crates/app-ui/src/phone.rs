//! The page that connects a phone: a QR code, files and text in both
//! directions. The server behind it is `core_engine::phone`.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use core_engine::desk::name_of;
use core_engine::filters::{self, Kind};
use core_engine::keyboard;
use core_engine::phone::{Device, Host, Network, Phone, Received, Trust, addresses};
#[cfg(feature = "tool-download")]
use core_engine::phone::{Loading, Order, Progress};
use core_engine::toolbox::Task;
use eframe::egui::{self, Key, Modifiers, Rect, Sense, Ui, pos2, vec2};

use crate::app::Launcher;
use crate::desk::{Purpose, edit_key};
use crate::desk_view::Weight;
use crate::edit::Edit;
use crate::i18n::{self, tr};
use crate::ink::{Ink, Side, Symbol};
use crate::panes::draw_switch;
use crate::search::Shared;
use crate::text::{Font, Style, sanitize};
use crate::theme;
use crate::view::{Look, draw_picture, draw_scrollbar, text_field, wheel_over};
use crate::win::host::Event;
use crate::win::{self, clipboard, shell};

const ROW: f32 = 34.0;
const CODE: f32 = 236.0;
/// As many as anybody scrolls through on a phone.
const MOST_FOUND: usize = 60;
const FILES: [Kind; 8] = [
    Kind::Pdf,
    Kind::Document,
    Kind::Code,
    Kind::Image,
    Kind::Audio,
    Kind::Video,
    Kind::Archive,
    Kind::Other,
];

/// What phones may use of this program.
struct Program {
    shared: Arc<Shared>,
    #[cfg(feature = "tool-download")]
    downloads: Arc<crate::downloads::Downloads>,
    changed: Box<dyn Fn() + Send + Sync>,
}

impl Host for Program {
    fn changed(&self) {
        (self.changed)();
    }

    fn may_search(&self) -> bool {
        self.shared.phone_search.load(Ordering::Relaxed)
    }

    fn find(&self, text: &str) -> Vec<PathBuf> {
        let search = |text: &str| -> Vec<PathBuf> {
            let (mut filter, words) = filters::parse(text);
            if filter.is_empty() {
                filter.kinds = FILES.into();
            }
            let index = self.shared.indexer.index().read();
            let hits = index.search(&words, &filter, MOST_FOUND, &HashMap::new());
            let files = hits.into_iter().filter(|h| !matches!(h.kind, Kind::App | Kind::Folder));
            files.map(|h| h.path.into()).collect()
        };
        let found = search(text);
        if !found.is_empty() {
            return found;
        }
        // Typed with the wrong keyboard, as in the window.
        let (kinds, words) = match text.split_once(": ") {
            Some((kind, words)) => (format!("{kind}: "), words),
            None => (String::new(), text),
        };
        let others = keyboard::other_layout(words).into_iter();
        others.map(|words| search(&(kinds.clone() + &words))).find(|f| !f.is_empty()).unwrap_or_default()
    }

    #[cfg(feature = "tool-download")]
    fn has_downloads(&self) -> bool {
        true
    }

    #[cfg(feature = "tool-download")]
    fn downloads(&self) -> Option<Vec<Loading>> {
        use core_engine::download::{State, title};
        self.downloads.engine();
        let views = self.downloads.views().into_iter().map(|view| Loading {
            id: view.id,
            name: title(&view),
            progress: match &view.state {
                State::Paused | State::Cancelled => Progress::Paused,
                State::Finished => Progress::Finished,
                State::Failed(error) => Progress::Failed(error.to_string()),
                _ => Progress::Active,
            },
            done: view.done,
            size: view.size,
            speed: view.speed,
        });
        Some(views.collect())
    }

    #[cfg(feature = "tool-download")]
    fn download(&self, order: Order) -> Result<(), String> {
        match order {
            Order::Start(url) => self.downloads.start(url, None).map(|_| ()),
            Order::Pause(id) => {
                self.downloads.engine().pause(id);
                Ok(())
            }
            Order::Resume(id) => {
                self.downloads.engine().resume(id);
                Ok(())
            }
        }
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
    files: Vec<PathBuf>,
    text: Edit,
    /// Text of several lines, which the field cannot show.
    whole: Option<String>,
    /// The phone showed the screen when we last looked.
    was_watched: bool,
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
        let program = Program {
            shared: self.shared.clone(),
            #[cfg(feature = "tool-download")]
            downloads: self.downloads.clone(),
            changed: Box::new(move || {
                let _ = reports.send(Event::PhoneNews);
                wake.request_repaint();
            }),
        };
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
                files: Vec::new(),
                text: Edit::default(),
                whole: None,
                was_watched: false,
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
            link.text.insert(text);
            link.whole = None;
            link.share();
        }
    }

    pub(crate) fn phone_key(&mut self, ctx: &egui::Context, key: Key, repeat: bool, modifiers: Modifiers) {
        let Some(link) = &mut self.phone else { return };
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

        // Taken out while it is drawn, so that everything else stays usable.
        let Some(mut link) = self.phone.take() else { return };
        let column = Rect::from_min_size(body.min, vec2(CODE + 2.0 * theme::PADDING, body.height()));
        let mut restart = None;
        let mut firewall = false;
        self.draw_code(ui, ink, column, &link, &mut restart, &mut firewall);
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
        if firewall {
            self.offer_task(ui.ctx(), Task::OpenFirewall);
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
        firewall: &mut bool,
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
            let why = link.trouble.as_deref().unwrap_or("Closed after 15 minutes without a phone");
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
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(2));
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
            let label = tr("The page does not open?");
            let at = pos2(column.center().x, column.bottom() - 18.0);
            let width = self.text.write(ink, at, Side::Middle, &label, style, column.width() - 28.0, None);
            let place = Rect::from_center_size(at, vec2(width + 12.0, 24.0));
            if ink.interact(ui, place, ui.scope_id().with("firewall"), Sense::click()).clicked() {
                *firewall = true;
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
            y = self.draw_trust(ui, ink, area, y, &server, link.network.as_ref()) + 14.0;
        }
        heading(self, &mut y, "Text for the phone");
        let field = Rect::from_min_size(pos2(left, y), vec2(width, 32.0));
        ink.frame(field, 7, self.theme.hover, self.theme.accent.gamma_multiply(0.7));
        let id = ui.scope_id().with("phone text");
        let hint = "Type or paste; it appears on the phone";
        let look = Look { size: 14.0, color: self.theme.text, hint, focused: true, secret: false, id };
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
