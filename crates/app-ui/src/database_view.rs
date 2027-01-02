//! Drawing of the page for databases.

use core_engine::desk::name_of;
use core_engine::os;
use core_engine::sqlite::{Cell, Format, Row};
use eframe::egui::{self, Rect, Sense, Ui, pos2, vec2};

use crate::app::Launcher;
use crate::database::{DatabasePage, Goal, Grid, Panel, Phase};
use crate::desk::Purpose;
use crate::desk_view::Weight;
use crate::i18n::tr;
use crate::ink::{Ink, Side, Symbol};
use crate::lines::Lines;
use crate::text::{Font, Style, sanitize};
use crate::theme;
use crate::view::{Look, as_shown, draw_scrollbar, grouped, text_field, wheel_over};

const SIDE: f32 = 190.0;
const ROW: f32 = 28.0;
const HEAD: f32 = 30.0;
const LINE: f32 = 21.0;
const BAR: f32 = 44.0;

/// What was clicked in a list with columns.
enum Hit {
    Title(usize),
    Cell(usize, usize, bool),
}

/// One line of a text that may have several.
fn first_line(text: &str) -> String {
    let (line, more) = text.split_once('\n').map_or((text, ""), |(line, _)| (line, " ↵ …"));
    format!("{}{more}", sanitize(line))
}

impl Launcher {
    pub(crate) fn draw_database(&mut self, ui: &Ui, ink: &Ink, top: Rect, body: Rect) {
        // Taken out while it is drawn, so that everything else stays usable.
        let Some(mut page) = self.database.take() else { return };
        let id = page.id();
        let stays = self.draw_database_top(ui, ink, top, &mut page);
        if stays {
            self.draw_database_body(ui, ink, body, &mut page);
            // Opening another file has put a new page here already.
            if self.database.is_none() {
                self.database = Some(page);
            }
        }
        debug_assert!(self.database.as_ref().is_none_or(|p| p.id() >= id));
        for goal in std::mem::take(&mut self.database_goals) {
            self.export_database(ui.ctx(), goal);
        }
    }

    fn draw_database_top(&mut self, ui: &Ui, ink: &Ink, top: Rect, page: &mut DatabasePage) -> bool {
        let back = pos2(top.left() + theme::PADDING + 8.0, top.center().y);
        if self.symbol_button(ui, ink, back, Symbol::Back, false, "Back") {
            if matches!(page.panel, Panel::Rows) {
                return false;
            }
            page.show_rows();
        }
        let mut right = top.right() - theme::PADDING;
        let mut button = |this: &mut Self, label, is_on, id| {
            let weight = if is_on { Weight::Main } else { Weight::Plain };
            let (left, clicked) = this.button(ui, ink, pos2(right, back.y), label, weight, id);
            right = left - 8.0;
            clicked
        };
        if matches!(page.phase, Phase::Open) {
            let is_sql = matches!(page.panel, Panel::Sql { .. });
            let is_structure = matches!(page.panel, Panel::Structure { .. });
            let is_export = matches!(page.panel, Panel::Export);
            if button(self, "Export", is_export, "db export") {
                page.show_rows();
                if !is_export {
                    page.panel = Panel::Export;
                }
            }
            if button(self, "Structure", is_structure, "db structure") {
                page.show_rows();
                if !is_structure {
                    page.panel = Panel::Structure { scroll: 0.0 };
                }
            }
            if button(self, "SQL", is_sql, "db sql") {
                if is_sql {
                    page.show_rows();
                } else {
                    page.show_sql();
                }
            }
        } else if !matches!(page.phase, Phase::Opening) && button(self, "Choose a file…", true, "db choose")
        {
            self.choose_files(ui.ctx(), Purpose::Database);
        }
        let name = page.path.as_deref().map_or_else(|| tr("SQLite database").into_owned(), name_of);
        let (name, _) = as_shown(&name, true, &[]);
        let at = pos2(back.x + 26.0, back.y);
        let style = Style::new(18.0, self.theme.text).font(Font::Semibold);
        self.text.write(ink, at, Side::Start, &name, style, right - at.x - 8.0, None);
        true
    }

    fn draw_database_body(&mut self, ui: &Ui, ink: &Ink, body: Rect, page: &mut DatabasePage) {
        let (title, note) = match &page.phase {
            Phase::Open if page.tables.is_empty() && !matches!(page.panel, Panel::Sql { .. }) => {
                ("There are no tables in it", String::new())
            }
            Phase::Open => return self.draw_open_database(ui, ink, body, page),
            Phase::Opening => ("Opening…", String::new()),
            Phase::Empty => ("Choose a database", "Files such as .db, .sqlite and .sqlite3".into()),
            Phase::Failed(why) => ("It could not be opened", why.clone()),
        };
        let style = Style::new(16.0, self.theme.text);
        self.write_centered(ink, body, body.center().y - 14.0, &tr(title), style);
        let style = Style::new(13.0, self.theme.muted);
        self.write_centered(ink, body, body.center().y + 12.0, &tr(&note), style);
    }

    fn draw_open_database(&mut self, ui: &Ui, ink: &Ink, body: Rect, page: &mut DatabasePage) {
        let side = Rect::from_min_size(body.min, vec2(SIDE.min(body.width() * 0.3), body.height()));
        self.draw_tables(ui, ink, side, page);
        let edge = Rect::from_min_size(side.right_top(), vec2(1.0, body.height()));
        ink.fill(edge, 0, self.theme.hairline);
        let area = Rect::from_min_max(pos2(side.right() + 1.0, body.top()), body.max);
        match &mut page.panel {
            Panel::Rows => self.draw_rows(ui, ink, area, page),
            Panel::Value { .. } => self.draw_value(ui, ink, area, page),
            Panel::New { .. } => self.draw_new(ui, ink, area, page),
            Panel::Sql { .. } => self.draw_sql(ui, ink, area, page),
            Panel::Structure { .. } => self.draw_structure(ui, ink, area, page),
            Panel::Export => self.draw_export(ui, ink, area, page),
        }
    }

    fn draw_tables(&mut self, ui: &Ui, ink: &Ink, area: Rect, page: &mut DatabasePage) {
        let content = 16.0 + page.tables.len() as f32 * 32.0;
        page.side_scroll -= wheel_over(ui, ink.rect(area));
        page.side_scroll = page.side_scroll.clamp(0.0, (content - area.height()).max(0.0));
        let clipped = ink.clip(area);
        let mut chosen = None;
        for (index, table) in page.tables.iter().enumerate() {
            let y = area.top() + 8.0 - page.side_scroll + index as f32 * 32.0;
            let row = Rect::from_min_size(pos2(area.left() + 8.0, y), vec2(area.width() - 16.0, 30.0));
            let shown = row.intersect(area);
            if shown.height() <= 0.0 {
                continue;
            }
            let hit = clipped.interact(ui, shown, ui.scope_id().with(("db table", index)), Sense::click());
            let is_current = index == page.table;
            if is_current {
                clipped.fill(row, 7, self.theme.selected);
            } else if hit.hovered() {
                clipped.fill(row, 7, self.theme.hover);
            }
            let count = match table.rows {
                _ if table.is_view => tr("view").into_owned(),
                Some(count) => grouped(count as usize),
                None => "…".into(),
            };
            let style = Style::new(11.5, self.theme.faint);
            let end = pos2(row.right() - 10.0, row.center().y);
            let used = self.text.write(&clipped, end, Side::End, &count, style, 80.0, None);
            let style = Style::new(13.5, if is_current { self.theme.text } else { self.theme.muted });
            let at = pos2(row.left() + 10.0, row.center().y);
            let (name, _) = as_shown(&table.name, true, &[]);
            self.text.write(&clipped, at, Side::Start, &name, style, row.width() - 28.0 - used, None);
            if hit.clicked() {
                chosen = Some(index);
            }
        }
        draw_scrollbar(ink, area, page.side_scroll, content, self.theme.key_border);
        if let Some(index) = chosen {
            page.choose_table(index);
        }
    }

    fn draw_rows(&mut self, ui: &Ui, ink: &Ink, area: Rect, page: &mut DatabasePage) {
        let bar = Rect::from_min_size(area.min, vec2(area.width(), BAR));
        let mut right = bar.right() - 12.0;
        let middle = bar.center().y;
        if page.can_change() {
            let is_chosen = page.chosen_key().is_some();
            if is_chosen {
                let (left, clicked) =
                    self.button(ui, ink, pos2(right, middle), "Delete row", Weight::Plain, "db delete");
                right = left - 8.0;
                if clicked {
                    self.database_deletes = true;
                }
            }
            let (left, clicked) =
                self.button(ui, ink, pos2(right, middle), "New row", Weight::Plain, "db new");
            right = left - 8.0;
            if clicked {
                return page.show_new();
            }
        }
        let count = page.rows().len();
        let total = page.page.as_ref().and_then(|p| p.as_ref().ok()).and_then(|p| p.total);
        let has_more = total.map_or(count >= crate::database::AT_ONCE, |t| page.from + (count as u64) < t);
        for (symbol, tip, forward, is_there) in [
            (Symbol::Down, "Next rows (Page Down)", true, has_more),
            (Symbol::Up, "Previous rows (Page Up)", false, page.from > 0),
        ] {
            if is_there || page.from > 0 || has_more {
                let at = pos2(right - 13.0, middle);
                right -= 30.0;
                if is_there && self.symbol_button(ui, ink, at, symbol, false, tip) {
                    page.turn(forward);
                }
            }
        }
        let field =
            Rect::from_min_max(pos2(bar.left() + 12.0, middle - 15.0), pos2(right - 4.0, middle + 15.0));
        ink.frame(field, 7, self.theme.hover, self.theme.accent.gamma_multiply(0.6));
        let look = Look {
            size: 14.0,
            color: self.theme.text,
            hint: "Search in this table…",
            focused: true,
            secret: false,
            code: false,
            id: ui.scope_id().with("db search"),
        };
        let place = field.shrink2(vec2(9.0, 1.0));
        text_field(&mut self.text, &self.theme, ui, ink, place, &mut page.search, &look);

        let list = Rect::from_min_max(pos2(area.left(), bar.bottom()), area.max);
        let Some(table) = page.tables.get(page.table) else { return };
        let titles: Vec<(String, String)> = table
            .columns
            .iter()
            .enumerate()
            .map(|(at, column)| {
                let arrow = match page.order {
                    Some((by, false)) if by == at => " ▲",
                    Some((by, true)) if by == at => " ▼",
                    _ => "",
                };
                (column.name.clone(), arrow.to_owned())
            })
            .collect();
        let mut hit = None;
        match &page.page {
            None => {
                let style = Style::new(14.0, self.theme.muted);
                self.write_centered(ink, list, list.center().y, &tr("Loading…"), style);
            }
            Some(Err(why)) => {
                let style = Style::new(14.0, self.theme.danger);
                self.write_centered(ink, list, list.center().y, &tr(&sanitize(why)), style);
            }
            Some(Ok(rows)) => {
                hit = self.draw_cells(ui, ink, list, (&titles, &rows.rows), &mut page.grid, "db");
                if rows.rows.is_empty() {
                    let style = Style::new(14.0, self.theme.muted);
                    self.write_centered(ink, list, list.center().y, &tr("No rows"), style);
                }
            }
        }
        match hit {
            Some(Hit::Title(column)) => page.sort_by(column),
            Some(Hit::Cell(row, column, is_double)) => {
                (page.grid.row, page.grid.column) = (row, column);
                if is_double {
                    page.open_value();
                }
            }
            None => {}
        }
    }

    /// `titles` with what stands after each.
    fn draw_cells(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        area: Rect,
        (titles, rows): (&[(String, String)], &[Row]),
        grid: &mut Grid,
        id: &'static str,
    ) -> Option<Hit> {
        if grid.widths.len() != titles.len() {
            return None;
        }
        let width: f32 = grid.widths.iter().sum();
        let list = Rect::from_min_max(pos2(area.left(), area.top() + HEAD), area.max);
        let height = ROW * rows.len() as f32 + 10.0;
        let (over, sideways) = ui.input(|i| {
            let over = i.pointer.latest_pos().is_none_or(|p| ink.rect(area).contains(p));
            (over, i.smooth_scroll_delta().x)
        });
        if over {
            // To the right shows what is on the right, whichever side is first.
            grid.scroll.x -= if ink.is_mirrored() { -sideways } else { sideways };
        }
        grid.scroll.y -= wheel_over(ui, ink.rect(area));
        if std::mem::take(&mut grid.follows) {
            let top = grid.row as f32 * ROW;
            grid.scroll.y = grid.scroll.y.min(top).max(top + ROW + 10.0 - list.height());
            let left: f32 = grid.widths[..grid.column.min(titles.len())].iter().sum();
            let own = grid.widths.get(grid.column).copied().unwrap_or(0.0);
            grid.scroll.x = grid.scroll.x.max(left + own - area.width()).min(left);
        }
        grid.scroll.x = grid.scroll.x.clamp(0.0, (width - area.width()).max(0.0));
        grid.scroll.y = grid.scroll.y.clamp(0.0, (height - list.height()).max(0.0));

        let mut hit = None;
        let (clipped, head) = (ink.clip(list), Rect::from_min_size(area.min, vec2(area.width(), HEAD)));
        let in_head = ink.clip(head);
        in_head.fill(head, 0, self.theme.hover);
        let first = (grid.scroll.y / ROW) as usize;
        let last = ((grid.scroll.y + list.height()) / ROW) as usize + 1;
        let row_at = |row: usize| list.top() + row as f32 * ROW - grid.scroll.y;
        let current = Rect::from_min_size(pos2(area.left(), row_at(grid.row)), vec2(area.width(), ROW));
        if !rows.is_empty() {
            clipped.fill(current, 0, self.theme.hover);
        }
        let mut x = area.left() - grid.scroll.x;
        for (column, ((title, mark), wide)) in titles.iter().zip(&grid.widths).enumerate() {
            let (left, right) = (x, x + wide);
            x = right;
            if right <= area.left() || left >= area.right() {
                continue;
            }
            let place = Rect::from_min_max(pos2(left, head.top()), pos2(right, head.bottom()));
            let shown = place.intersect(head);
            let over = in_head.interact(ui, shown, ui.scope_id().with((id, "title", column)), Sense::click());
            if over.hovered() {
                in_head.fill(place, 0, self.theme.key_fill);
            }
            if over.clicked() {
                hit = Some(Hit::Title(column));
            }
            let style = Style::new(12.5, self.theme.muted).font(Font::Semibold);
            let at = pos2(left + 10.0, place.center().y);
            let (title, _) = as_shown(&sanitize(title), true, &[]);
            self.text.write(&in_head, at, Side::Start, &(title + mark), style, wide - 16.0, None);
            let line = Rect::from_min_size(pos2(right - 1.0, head.top()), vec2(1.0, area.height()));
            ink.clip(area).fill(line, 0, self.theme.hairline);

            for (index, row) in rows.iter().enumerate().take(last).skip(first) {
                let cell = Rect::from_min_size(pos2(left, row_at(index)), vec2(*wide, ROW));
                let hitbox = cell.intersect(list);
                if hitbox.height() <= 0.0 {
                    continue;
                }
                let over = clipped.interact(
                    ui,
                    hitbox,
                    ui.scope_id().with((id, "cell", index, column)),
                    Sense::click(),
                );
                if over.clicked() || over.double_clicked() {
                    hit = Some(Hit::Cell(index, column, over.double_clicked()));
                }
                if (index, column) == (grid.row, grid.column) {
                    clipped.frame(cell, 3, self.theme.selected, self.theme.accent.gamma_multiply(0.7));
                }
                self.draw_cell(&clipped, cell, &row.cells[column]);
            }
        }
        draw_scrollbar(ink, list, grid.scroll.y, height, self.theme.key_border);
        if width > area.width() + 0.5 {
            let length = (area.width() * area.width() / width).max(24.0);
            let left = area.left() + (area.width() - length) * grid.scroll.x / (width - area.width());
            let bar = Rect::from_min_size(pos2(left, area.bottom() - 5.0), vec2(length, 3.0));
            ink.fill(bar, 2, self.theme.key_border);
        }
        hit
    }

    fn draw_cell(&mut self, ink: &Ink, place: Rect, cell: &Cell) {
        let (text, color) = match cell {
            Cell::Null => ("NULL".to_owned(), self.theme.faint),
            Cell::Number(number) => (number.clone(), self.theme.text),
            Cell::Text(text, is_cut) => (first_line(text) + if *is_cut { "…" } else { "" }, self.theme.text),
            Cell::Blob(size) => (os::size(*size), self.theme.faint),
        };
        let style = Style::new(13.5, color);
        let at = pos2(place.left() + 10.0, place.center().y);
        self.text.write(ink, at, Side::Start, &text, style, place.width() - 16.0, None);
    }

    /// An area for text with several lines. Clicking puts the caret there.
    fn draw_lines(&mut self, ui: &Ui, ink: &Ink, area: Rect, lines: &mut Lines, font: Font, is_open: bool) {
        let border = if is_open { self.theme.accent.gamma_multiply(0.6) } else { self.theme.key_border };
        ink.frame(area, 8, self.theme.hover, border);
        let inner = area.shrink(8.0);
        let (count, at, is_all) = (lines.rows().len(), lines.at(), lines.is_all());
        let content = count as f32 * LINE;
        let wheel = wheel_over(ui, ink.rect(area));
        lines.scroll -= wheel;
        // Typing and the arrow keys keep the caret in sight.
        if ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(_) | egui::Event::Key { .. })))
        {
            let top = at as f32 * LINE;
            lines.scroll = lines.scroll.min(top).max(top + LINE - inner.height());
        }
        lines.scroll = lines.scroll.clamp(0.0, (content - inner.height()).max(0.0));
        let scroll = lines.scroll;
        let (first, clipped) = ((scroll / LINE) as usize, ink.clip(inner));
        let mut chosen = None;
        for (index, edit) in lines.rows().iter_mut().enumerate().skip(first) {
            let y = inner.top() + index as f32 * LINE - scroll;
            if y >= inner.bottom() {
                break;
            }
            let place = Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), LINE));
            let id = ui.scope_id().with(("line", index));
            if is_all && !edit.text().is_empty() {
                clipped.fill(place, 2, self.theme.accent.gamma_multiply(0.3));
            }
            if index == at || edit.text().len() < 4000 {
                let (size, color) = (14.0, self.theme.text);
                let (focused, code) = (is_open && index == at, font == Font::Mono);
                let look = Look { size, color, hint: "", focused, secret: false, code, id };
                if text_field(&mut self.text, &self.theme, ui, &clipped, place, edit, &look) {
                    chosen = Some(index);
                }
            } else {
                // Nobody reads that much of one line, and it takes long to draw.
                let text = sanitize(&edit.text()[..edit.text().floor_char_boundary(1000)]);
                let style = Style::new(14.0, self.theme.text).font(font);
                let start = pos2(place.left(), place.center().y);
                self.text.write(&clipped, start, Side::Start, &text, style, place.width(), None);
                if clipped.interact(ui, place.intersect(inner), id, Sense::click()).clicked() {
                    chosen = Some(index);
                }
            }
        }
        if let Some(index) = chosen {
            lines.select_line(index);
        }
        draw_scrollbar(ink, area, scroll, content + 16.0, self.theme.key_border);
    }

    /// A heading, and buttons at the end; tells which was clicked.
    fn draw_panel_bar(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        area: Rect,
        title: &str,
        buttons: &[(&'static str, Weight)],
    ) -> Option<&'static str> {
        let middle = area.top() + BAR / 2.0;
        let (mut right, mut chosen) = (area.right() - 12.0, None);
        for (label, weight) in buttons {
            let (left, clicked) = self.button(ui, ink, pos2(right, middle), label, *weight, ("db", *label));
            right = left - 8.0;
            if clicked {
                chosen = Some(*label);
            }
        }
        let style = Style::new(14.5, self.theme.text).font(Font::Semibold);
        let at = pos2(area.left() + 14.0, middle);
        self.text.write(ink, at, Side::Start, title, style, right - at.x - 6.0, None);
        chosen
    }

    fn draw_value(&mut self, ui: &Ui, ink: &Ink, area: Rect, page: &mut DatabasePage) {
        let column = page.current().and_then(|t| t.columns.get(page.grid.column)).cloned();
        let Panel::Value { lines, is_fixed, bytes, .. } = &mut page.panel else { return };
        let mut title = column.as_ref().map(|c| sanitize(&c.name)).unwrap_or_default();
        if let Some(kind) = column.as_ref().map(|c| &c.kind).filter(|k| !k.is_empty()) {
            title += &format!("  ({})", sanitize(kind));
        }
        let mut buttons = Vec::new();
        if *is_fixed {
            if bytes.is_some() {
                buttons.push(("Save as a file…", Weight::Main));
            }
            buttons.push(("Back", Weight::Plain));
        } else {
            buttons.extend([("Save", Weight::Main), ("Cancel", Weight::Plain)]);
            if column.is_some_and(|c| !c.is_required) {
                buttons.push(("No value (NULL)", Weight::Plain));
            }
        }
        let chosen = self.draw_panel_bar(ui, ink, area, &title, &buttons);
        let mut place = Rect::from_min_max(
            pos2(area.left() + 12.0, area.top() + BAR),
            pos2(area.right() - 12.0, area.bottom() - 12.0),
        );
        if let Some(bytes) = bytes {
            let text = if *bytes > 1024 {
                format!("{}, and this is the beginning", os::size(*bytes as u64))
            } else {
                os::size(*bytes as u64)
            };
            let style = Style::new(12.5, self.theme.muted);
            let at = pos2(place.left() + 2.0, place.top() + 8.0);
            self.text.write(ink, at, Side::Start, &tr(&text), style, place.width(), None);
            place.min.y += 24.0;
        }
        let font = if bytes.is_some() { Font::Mono } else { Font::Regular };
        self.draw_lines(ui, ink, place, lines, font, !*is_fixed);
        match chosen {
            Some("Save") => page.save_value(false),
            Some("No value (NULL)") => page.save_value(true),
            Some("Save as a file…") => self.database_goals.push(Goal::Value),
            Some(_) => page.show_rows(),
            None => {}
        }
    }

    fn draw_new(&mut self, ui: &Ui, ink: &Ink, area: Rect, page: &mut DatabasePage) {
        let columns = page.current().map(|t| t.columns.clone()).unwrap_or_default();
        let Panel::New { fields, at, scroll } = &mut page.panel else { return };
        let buttons = [("Save", Weight::Main), ("Cancel", Weight::Plain)];
        let chosen = self.draw_panel_bar(ui, ink, area, &tr("New row"), &buttons);
        let list = Rect::from_min_max(pos2(area.left(), area.top() + BAR), area.max);
        let content = fields.len() as f32 * 42.0 + 12.0;
        *scroll -= wheel_over(ui, ink.rect(list));
        if ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))) {
            let top = *at as f32 * 42.0;
            *scroll = scroll.min(top).max(top + 54.0 - list.height());
        }
        *scroll = scroll.clamp(0.0, (content - list.height()).max(0.0));
        let clipped = ink.clip(list);
        let names = (area.width() * 0.34).min(220.0);
        let mut focus = None;
        for (index, (column, edit)) in fields.iter_mut().enumerate() {
            let y = list.top() + index as f32 * 42.0 - *scroll;
            let Some(column) = columns.get(*column).filter(|_| y < list.bottom() && y > list.top() - 42.0)
            else {
                continue;
            };
            let needs = column.is_required && column.default.is_none() && !column.is_key;
            let name = sanitize(&column.name) + if needs { " *" } else { "" };
            let style = Style::new(13.5, self.theme.text);
            let start = pos2(area.left() + 14.0, y + 17.0);
            self.text.write(&clipped, start, Side::Start, &name, style, names - 20.0, None);
            let field =
                Rect::from_min_max(pos2(area.left() + names, y + 1.0), pos2(area.right() - 14.0, y + 33.0));
            let is_current = index == *at;
            let border =
                if is_current { self.theme.accent.gamma_multiply(0.7) } else { self.theme.key_border };
            clipped.frame(field, 7, self.theme.hover, border);
            let hint = match &column.default {
                Some(value) => sanitize(value),
                None if column.is_key && column.kind.eq_ignore_ascii_case("integer") => "Automatic".into(),
                None => sanitize(&column.kind),
            };
            let id = ui.scope_id().with(("db field", index));
            let color = self.theme.text;
            let look =
                Look { size: 14.0, color, hint: &hint, focused: is_current, secret: false, code: false, id };
            let place = field.shrink2(vec2(9.0, 1.0));
            if text_field(&mut self.text, &self.theme, ui, &clipped, place, edit, &look) {
                focus = Some(index);
            }
        }
        *at = focus.unwrap_or(*at);
        draw_scrollbar(ink, list, *scroll, content, self.theme.key_border);
        match chosen {
            Some("Save") => page.save_new(),
            Some(_) => page.show_rows(),
            None => {}
        }
    }

    fn draw_sql(&mut self, ui: &Ui, ink: &Ink, area: Rect, page: &mut DatabasePage) {
        let Panel::Sql { lines, outcome, is_running, grid } = &mut page.panel else { return };
        let label = if *is_running { "Running…" } else { "Run" };
        let title = tr("SQL statements").into_owned();
        let chosen = self.draw_panel_bar(ui, ink, area, &title, &[(label, Weight::Main)]);
        let height = (area.height() * 0.34).clamp(70.0, 190.0);
        let place = Rect::from_min_size(
            pos2(area.left() + 12.0, area.top() + BAR),
            vec2(area.width() - 24.0, height),
        );
        self.draw_lines(ui, ink, place, lines, Font::Mono, !*is_running);
        let rest = Rect::from_min_max(pos2(area.left(), place.bottom() + 8.0), area.max);
        let note = Rect::from_min_size(rest.min, vec2(rest.width(), 24.0));
        let at = pos2(note.left() + 14.0, note.center().y);
        let (text, color) = match outcome {
            None => (
                "Statements that change something work too, all together or not at all".into(),
                self.theme.faint,
            ),
            Some(Err(why)) => (sanitize(why), self.theme.danger),
            Some(Ok(result)) => {
                let text = match (result.changed, result.is_cut) {
                    (Some(count), _) => format!("Done · {} rows changed", grouped(count as usize)),
                    (None, true) => format!("The first {} rows", grouped(result.rows.len())),
                    (None, false) => format!("{} rows", grouped(result.rows.len())),
                };
                (text, self.theme.muted)
            }
        };
        let style = Style::new(13.0, color);
        self.text.write(ink, at, Side::Start, &tr(&text), style, note.width() - 28.0, None);
        if let Some(Ok(result)) = outcome {
            let titles: Vec<_> = result.columns.iter().map(|c| (c.clone(), String::new())).collect();
            let list = Rect::from_min_max(pos2(rest.left(), note.bottom() + 4.0), rest.max);
            if !titles.is_empty()
                && let Some(Hit::Cell(row, column, _)) =
                    self.draw_cells(ui, ink, list, (&titles, &result.rows), grid, "sql")
            {
                (grid.row, grid.column) = (row, column);
            }
        }
        if chosen == Some("Run") {
            page.run();
        }
    }

    fn draw_structure(&mut self, ui: &Ui, ink: &Ink, area: Rect, page: &mut DatabasePage) {
        let Some(table) = page.tables.get(page.table).cloned() else { return };
        let Panel::Structure { scroll } = &mut page.panel else { return };
        let buttons = [("Copy", Weight::Plain)];
        let chosen = self.draw_panel_bar(ui, ink, area, &sanitize(&table.name), &buttons);
        let list = Rect::from_min_max(pos2(area.left(), area.top() + BAR), area.max);
        *scroll -= wheel_over(ui, ink.rect(list));
        let clipped = ink.clip(list);
        let start = list.top() - *scroll;
        let (left, width) = (area.left() + 14.0, area.width() - 28.0);
        let mut y = start;
        for column in &table.columns {
            let mut facts = Vec::new();
            if !column.kind.is_empty() {
                facts.push(sanitize(&column.kind));
            }
            facts.extend(column.is_key.then(|| "primary key".into()));
            facts.extend(column.is_required.then(|| "required".into()));
            facts.extend(column.is_computed.then(|| "computed".into()));
            facts.extend(column.default.as_ref().map(|d| format!("default {}", sanitize(d))));
            let style = Style::new(13.5, self.theme.text);
            let name = sanitize(&column.name);
            self.text.write(&clipped, pos2(left, y + 13.0), Side::Start, &name, style, width * 0.4, None);
            let style = Style::new(12.5, self.theme.muted);
            let at = pos2(left + width * 0.42, y + 13.0);
            self.text.write(&clipped, at, Side::Start, &tr(&facts.join(" · ")), style, width * 0.57, None);
            y += 26.0;
        }
        y += 12.0;
        let style = Style::new(12.5, self.theme.muted).font(Font::Mono);
        for line in table.sql.lines() {
            if y > list.top() - LINE && y < list.bottom() {
                // Statements always read from left to right.
                let side = if ink.is_mirrored() { Side::End } else { Side::Start };
                let at = pos2(if ink.is_mirrored() { left + width } else { left }, y + 10.0);
                self.text.write(&clipped, at, side, &sanitize(line), style, width, None);
            }
            y += LINE;
        }
        let content = y - start + 12.0;
        *scroll = scroll.clamp(0.0, (content - list.height()).max(0.0));
        draw_scrollbar(ink, list, *scroll, content, self.theme.key_border);
        if chosen.is_some() {
            self.copy(&table.sql, "Copied");
        }
    }

    fn draw_export(&mut self, ui: &Ui, ink: &Ink, area: Rect, page: &mut DatabasePage) {
        let Some(table) = page.current() else { return };
        let title = format!("Export “{}”", sanitize(&table.name));
        self.draw_panel_bar(ui, ink, area, &tr(&title), &[]);
        let note = if page.search.text().trim().is_empty() {
            "All rows, in the order of the list"
        } else {
            "Only the rows that the search has found"
        };
        let style = Style::new(13.0, self.theme.muted);
        let at = pos2(area.left() + 14.0, area.top() + BAR + 6.0);
        self.text.write(ink, at, Side::Start, &tr(note), style, area.width() - 28.0, None);
        let choices = [
            ("CSV, for Excel and other programs", Goal::Table(Format::Csv)),
            ("JSON", Goal::Table(Format::Json)),
            ("SQL statements", Goal::Table(Format::Sql)),
            ("The whole database as SQL", Goal::All),
        ];
        let mut y = area.top() + BAR + 28.0;
        for (index, (label, goal)) in choices.into_iter().enumerate() {
            let row = Rect::from_min_size(pos2(area.left() + 10.0, y), vec2(area.width() - 20.0, 40.0));
            let hit = ink.interact(ui, row, ui.scope_id().with(("db format", index)), Sense::click());
            let fill = if hit.hovered() { self.theme.selected } else { self.theme.hover };
            ink.frame(row, 8, fill, self.theme.key_border);
            let style = Style::new(14.0, self.theme.text);
            let at = pos2(row.left() + 14.0, row.center().y);
            self.text.write(ink, at, Side::Start, &tr(label), style, row.width() - 28.0, None);
            if hit.clicked() {
                self.database_goals.push(goal);
            }
            y += 46.0;
        }
    }
}
