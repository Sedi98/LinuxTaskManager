//! Which columns a table shows, in what order and how wide, and the dialog that chooses them.
//! Kept in `columns.json`. Columns are named by their place in `rows::columns` ("spec"),
//! which never changes; "shown" indexes count only the visible ones, from the left.

use crate::{
    lang::tr,
    rows::{self, ColumnSpec},
    settings,
    shell::Page,
    table_page::TablePage,
};
use gpui_kit::{
    component::{
        WindowExt as _,
        button::ButtonVariant,
        checkbox::Checkbox,
        dialog::DialogButtonProps,
        scroll::ScrollableElement as _,
        v_flex,
    },
    *,
};
use serde_json::{Value, json};
use std::{fs, io, path::{Path, PathBuf}};

/// Narrowest and widest a column can be, in rems.
pub const MIN_WIDTH: f32 = 3.5;
pub const MAX_WIDTH: f32 = 100.;
/// Room that a wide Name column leaves for the others, which scroll beside it.
const BESIDE_NAME: f32 = 12.;

/// The column to sort by, as its spec, and whether it descends.
pub type Sort = (usize, bool);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    spec: usize,
    shown: bool,
    /// In rems, once the user has chosen one.
    width: Option<f32>,
}

/// Name is always shown and always first: rows open, close and indent there.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    page: Page,
    /// Every column of the page, hidden ones too, so they come back where they were.
    entries: Vec<Entry>,
}

impl Layout {
    pub fn new(page: Page) -> Self {
        let entries = (0..rows::columns(page).len())
            .map(|spec| Entry { spec, shown: !rows::columns(page)[spec].hidden, width: None })
            .collect();
        Self { page, entries }
    }

    fn specs(&self) -> &'static [ColumnSpec] {
        rows::columns(self.page)
    }

    fn shown(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.shown)
    }

    pub fn count(&self) -> usize {
        self.shown().count()
    }

    /// The spec behind a shown column.
    pub fn spec(&self, shown: usize) -> Option<usize> {
        self.shown().nth(shown).map(|e| e.spec)
    }

    pub fn shows(&self, spec: usize) -> bool {
        self.shown().any(|e| e.spec == spec)
    }

    /// The columns that can be hidden, in order: spec, name and whether it is shown.
    pub fn choices(&self) -> impl Iterator<Item = (usize, &'static str, bool)> {
        self.entries.iter().filter(|e| e.spec != 0).map(|e| (e.spec, tr(self.specs()[e.spec].name), e.shown))
    }

    pub fn set_shown(&mut self, spec: usize, shown: bool) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.spec == spec && spec != 0) {
            entry.shown = shown;
        }
    }

    /// Moves a shown column so that it ends up at `to` among the shown ones.
    pub fn move_shown(&mut self, from: usize, to: usize) {
        let place = |entries: &[Entry], shown: usize| {
            entries.iter().enumerate().filter(|(_, e)| e.shown).nth(shown).map(|(ix, _)| ix)
        };
        if from == 0 || to == 0 {
            return;
        }
        let Some(old) = place(&self.entries, from) else { return };
        let entry = self.entries.remove(old);
        let new = place(&self.entries, to - 1).map_or(self.entries.len(), |before| before + 1);
        self.entries.insert(new, entry);
    }

    /// The column that takes whatever width is left, and its minimum in rems.
    fn flexible(&self) -> (usize, f32) {
        let (spec, min) = rows::flexible_column(self.page);
        // Without it, Name fills the table.
        if self.shows(spec) { (spec, min) } else { (0, self.specs()[0].width) }
    }

    /// Width in rems of a column when the table is `available` rems wide.
    pub fn width(&self, spec: usize, available: f32) -> f32 {
        if let Some(width) = self.entries.iter().find(|e| e.spec == spec).and_then(|e| e.width) {
            let room = if spec == 0 { (available - BESIDE_NAME).max(MIN_WIDTH) } else { MAX_WIDTH };
            return width.min(room);
        }
        let (flexible, min) = self.flexible();
        if spec != flexible {
            return self.specs()[spec].width;
        }
        let others: f32 =
            self.shown().filter(|e| e.spec != spec).map(|e| self.width(e.spec, available)).sum();
        (available - others).max(min)
    }

    /// Takes over the widths, in rems, that the user dragged the shown columns to.
    pub fn resize(&mut self, widths: &[f32], available: f32) {
        let changed: Vec<_> = self
            .shown()
            .zip(widths)
            .map(|(e, width)| (e.spec, *width))
            // The others keep following the window.
            .filter(|(spec, width)| (self.width(*spec, available) - width).abs() > 0.05)
            .collect();
        for (spec, width) in changed {
            if let Some(entry) = self.entries.iter_mut().find(|e| e.spec == spec) {
                entry.width = Some(width.clamp(MIN_WIDTH, MAX_WIDTH));
            }
        }
    }

    fn to_json(&self, sort: Sort) -> Value {
        let specs = self.specs();
        let columns: Vec<_> = self
            .entries
            .iter()
            .map(|e| json!({ "key": specs[e.spec].key, "shown": e.shown, "width": e.width }))
            .collect();
        json!({ "columns": columns, "sort": specs[sort.0].key, "descending": sort.1 })
    }

    /// Reads what `to_json` wrote, perhaps by a version with other columns.
    fn parse(page: Page, saved: &Value) -> (Self, Sort) {
        let new = Self::new(page);
        let specs = new.specs();
        let find = |key: &Value| specs.iter().position(|s| Some(s.key) == key.as_str());
        let mut entries: Vec<Entry> = Vec::new();
        for column in saved["columns"].as_array().into_iter().flatten() {
            let Some(spec) = find(&column["key"]) else { continue };
            if entries.iter().any(|e| e.spec == spec) {
                continue;
            }
            entries.push(Entry {
                spec,
                shown: spec == 0 || column["shown"].as_bool().unwrap_or(true),
                width: column["width"].as_f64().map(|w| (w as f32).clamp(MIN_WIDTH, MAX_WIDTH)),
            });
        }
        // Columns this file doesn't know yet go after the one they follow by default.
        for entry in new.entries {
            if !entries.iter().any(|e| e.spec == entry.spec) {
                let before = entries.iter().position(|e| e.spec + 1 == entry.spec);
                entries.insert(before.map_or(0, |ix| ix + 1), entry);
            }
        }
        entries.sort_by_key(|e| e.spec != 0);
        let layout = Self { page, entries };
        let sort = find(&saved["sort"])
            .filter(|spec| layout.shows(*spec))
            .map_or((0, false), |spec| (spec, saved["descending"].as_bool().unwrap_or(false)));
        (layout, sort)
    }
}

pub fn file() -> PathBuf {
    settings::dir().join("columns.json")
}

/// Every page's entry in `file`, by title.
fn read(file: &Path) -> serde_json::Map<String, Value> {
    fs::read_to_string(file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn load(file: &Path, page: Page) -> (Layout, Sort) {
    Layout::parse(page, read(file).get(page.title()).unwrap_or(&Value::Null))
}

pub fn save(file: &Path, layout: &Layout, sort: Sort) -> io::Result<()> {
    let mut pages = read(file);
    pages.insert(layout.page.title().into(), layout.to_json(sort));
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(file, Value::Object(pages).to_string())
}

/// The "Select columns" dialog. Nothing changes until it is confirmed.
struct SelectColumns {
    layout: Layout,
}

impl Render for SelectColumns {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let boxes = self.layout.choices().map(|(spec, name, shown)| {
            Checkbox::new(("column", spec)).label(name).checked(shown).on_change(cx.listener(
                move |this, on: &bool, _, cx| {
                    this.layout.set_shown(spec, *on);
                    cx.notify();
                },
            ))
        });
        let rem = window.rem_size();
        // A small window scrolls the list and keeps the buttons in view.
        let room = (window.viewport_size().height - rem * 18.).max(rem * 8.);
        let (row, count) = (rem * 1.8, self.layout.choices().count() as f32);
        // Cutting a row in half shows that there are more.
        let rows = if row * count > room { (room / row).floor() + 0.4 } else { count };
        v_flex().gap_3().child(tr("Name is always shown.")).child(
            div().h(row * rows).child(
                v_flex().size_full().overflow_y_scrollbar().child(v_flex().gap_3().children(boxes)),
            ),
        )
    }
}

pub fn select(page: Entity<TablePage>, layout: Layout, window: &mut Window, cx: &mut App) {
    let form = cx.new(|_| SelectColumns { layout });
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (page, chosen) = (page.clone(), form.clone());
        dialog.confirm().title(tr("Select columns")).child(form.clone()).button_props(
            DialogButtonProps::default()
                .show_cancel(true)
                .ok_text(tr("Apply"))
                .ok_variant(ButtonVariant::Primary)
                .cancel_text(tr("Cancel"))
                .on_ok(move |_, _, cx| {
                    let layout = chosen.read(cx).layout.clone();
                    page.update(cx, |page, cx| page.change_columns(cx, |now| *now = layout));
                    true
                }),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::{Layout, MIN_WIDTH, load, save};
    use crate::{rows, shell::Page};
    use serde_json::json;

    fn keys(layout: &Layout) -> Vec<&'static str> {
        layout.shown().map(|e| layout.specs()[e.spec].key).collect()
    }

    #[test]
    fn a_layout_comes_back_from_its_file() {
        let file = std::env::temp_dir().join(format!("task-manager-columns-{}/c.json", std::process::id()));
        let mut users = Layout::new(Page::Users);
        users.set_shown(1, false);
        let mut details = Layout::new(Page::Details);
        details.move_shown(1, 3);
        details.resize(&[13., 6.5, 7., 9.], 200.);
        save(&file, &users, (0, true)).unwrap();
        save(&file, &details, (4, true)).unwrap();
        assert_eq!(load(&file, Page::Users), (users, (0, true)));
        assert_eq!(load(&file, Page::Details), (details, (4, true)));
        std::fs::write(&file, "garbage").unwrap();
        assert_eq!(load(&file, Page::Users), (Layout::new(Page::Users), (0, false)));
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn files_of_other_versions_and_broken_ones_still_work() {
        let saved = json!({
            "columns": [
                { "key": "gpu", "shown": true, "width": -4 },
                { "key": "gone" }, { "key": "gpu" }, 7,
                { "key": "name", "shown": false },
                { "key": "cpu", "shown": false },
            ],
            "sort": "cpu", "descending": true,
        });
        let (layout, sort) = Layout::parse(Page::Processes, &saved);
        // Name leads, `gpu` stays before the rest, and columns the file lacks follow their usual neighbors.
        assert_eq!(keys(&layout), ["name", "gpu", "pid", "status", "memory", "disk", "network"]);
        assert!(layout.choices().any(|(_, name, shown)| name == "Publisher" && !shown));
        assert_eq!(sort, (0, false), "a hidden column can't sort");
        assert_eq!(layout.width(7, 80.), MIN_WIDTH);
    }

    #[test]
    fn moving_counts_only_shown_columns_and_leaves_name_first() {
        let mut layout = Layout::new(Page::Startup);
        layout.set_shown(1, false);
        layout.move_shown(2, 1);
        assert_eq!(keys(&layout), ["name", "running", "impact", "publisher", "source", "command"]);
        for (from, to) in [(0, 2), (2, 0), (9, 1)] {
            layout.move_shown(from, to);
            assert_eq!(keys(&layout), ["name", "running", "impact", "publisher", "source", "command"]);
        }
        layout.move_shown(1, 2);
        assert_eq!(keys(&layout), ["name", "impact", "running", "publisher", "source", "command"]);
        layout.set_shown(0, false);
        assert!(layout.shows(0));
    }

    #[test]
    fn one_column_takes_the_rest_down_to_its_minimum() {
        let total = |l: &Layout, w| l.shown().map(|e| l.width(e.spec, w)).sum::<f32>();
        let mut layout = Layout::new(Page::Processes);
        assert_eq!(total(&layout, 80.), 80.);
        assert_eq!(layout.width(0, 10.), rows::flexible_column(Page::Processes).1);
        layout.set_shown(4, false);
        layout.resize(&[layout.width(0, 80.), 9.], 80.);
        assert_eq!((layout.width(1, 80.), total(&layout, 80.)), (9., 80.));
        // Name's own width leaves room for the others.
        layout.resize(&[70.], 80.);
        assert_eq!((layout.width(0, 200.), layout.width(0, 40.)), (70., 28.));
        // Without the last column, Name fills Details.
        let mut details = Layout::new(Page::Details);
        details.set_shown(rows::columns(Page::Details).len() - 1, false);
        assert_eq!(total(&details, 120.), 120.);
    }
}
