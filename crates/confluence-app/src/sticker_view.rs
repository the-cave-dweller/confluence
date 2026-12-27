//! The stickers of the library in one view that is scrolled, for the panel and
//! for the manager: a grid for each section, its heading with the marks of the
//! networks and its menu, and on top the heading of what is in sight, which
//! stays. Only what is looked at has widgets, and packs that are not here are
//! brought when they come near.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use confluence_core::ipc::{Reply, Request, feature};
use confluence_core::model::{Account, Protocol, Sticker, StickerFolder};
use gtk::{gdk, glib, graphene};

use crate::ask::{self, Question};
use crate::client::Client;
use crate::explain::explain;
use crate::i18n::{tr, trf};
use crate::sticker_grid::Grid;
use crate::sticker_mark::MarkButton;
use crate::sticker_shelf::{About, Act, Bringing, Icon, Key, Library, Part, Place, Section, Step, Tile, View, acts};
use crate::toasts::{Toast, Undoable};
use crate::{fit, motion, network, pictures, sheet};

/// Pixels decoded for a sticker, for each one it is wide: phones are dense.
const DENSE: u32 = 2;
/// And for the icon of a pack, which is shown at 32 at most.
const ICON: u32 = 64;
/// In a heading: the picture of a pack, and the sign of a folder.
const PICTURE: i32 = 24;
const SIGN: i32 = 18;
/// Stickers decoded at the same time, and kept once they are out of sight.
const DECODING: u32 = 4;
const KEPT: usize = 240;
/// What did not happen when the service refuses something about a pack.
const CHANGE: &str = "Could not change the stickers";

type OnSticker = Box<dyn Fn(&Rc<Sticker>)>;

/// How a place shows its stickers, and what it does with them.
pub struct Manner {
    /// Side of a sticker on a phone, and where there is more room.
    pub sides: (i32, i32),
    /// Every network that has a sticker is marked on it, and not only the first.
    pub all_networks: bool,
    pub tapped: OnSticker,
    /// Held, or clicked with the other button.
    pub held: OnSticker,
    /// Something else is in sight now.
    pub moved: Box<dyn Fn(&Key)>,
    /// Selects these as well. With it the headings show that they have a menu.
    pub select: Option<Box<dyn Fn(Vec<String>)>>,
}

/// The heading of a section.
struct Heading {
    root: gtk::Box,
    image: gtk::Image,
    title: gtk::Label,
    count: gtk::Label,
    line: gtk::Box,
    marks: RefCell<Vec<(Protocol, MarkButton)>>,
    more: gtk::Button,
    shown: RefCell<Option<Section>>,
    view: Weak<StickerView>,
}

impl Heading {
    fn new(view: &Weak<StickerView>) -> Rc<Heading> {
        let image = gtk::Image::new();
        image.set_size_request(PICTURE, PICTURE);
        let title = gtk::Label::new(None);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title.set_xalign(0.0);
        title.add_css_class("heading");
        let count = gtk::Label::new(None);
        count.add_css_class("dim-label");
        count.add_css_class("numeric");
        count.set_hexpand(true);
        count.set_xalign(0.0);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let more = gtk::Button::from_icon_name("view-more-symbolic");
        more.set_tooltip_text(Some(tr("Menu")));
        more.add_css_class("flat");
        more.add_css_class("network-mark");
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        root.add_css_class("sticker-heading");
        for part in [image.upcast_ref::<gtk::Widget>(), title.upcast_ref(), count.upcast_ref(), line.upcast_ref(), more.upcast_ref()] {
            root.append(part);
        }
        let (marks, shown) = Default::default();
        let this = Rc::new(Heading { root, image, title, count, line, marks, more, shown, view: view.clone() });
        let weak = Rc::downgrade(&this);
        this.more.connect_clicked(move |more| {
            if let Some(this) = weak.upgrade() {
                let middle = graphene::Point::new(more.width() as f32 / 2.0, more.height() as f32);
                let at = more.compute_point(&this.root, &middle).unwrap_or(middle);
                this.menu(at.x() as f64, at.y() as f64);
            }
        });
        let weak = Rc::downgrade(&this);
        on_menu(&this.root, move |x, y| {
            weak.upgrade().is_some_and(|this| {
                this.menu(x, y);
                true
            })
        });
        this
    }

    fn menu(&self, x: f64, y: f64) {
        let about = self.shown.borrow().as_ref().map(|section| section.about(None));
        if let (Some(view), Some(about)) = (self.view.upgrade(), about) {
            view.menu(about, &self.root, x, y);
        }
    }

    fn show(&self, section: &Section) {
        if self.shown.borrow().as_ref() == Some(section) {
            return;
        }
        let Some(view) = self.view.upgrade() else { return };
        let icon = self.shown.borrow().as_ref().map(|section| section.icon.clone());
        if icon.as_ref() != Some(&section.icon) {
            self.image.set_pixel_size(if matches!(section.icon, Icon::File(_)) { PICTURE } else { SIGN });
            view.show_icon(&section.icon, &self.image);
        }
        let title = if section.is_archived { format!("{} · {}", section.title, tr("In the archive")) } else { section.title.clone() };
        self.title.set_text(&title);
        self.title.set_tooltip_text(Some(&title));
        let ready = section.parts.iter().flat_map(Part::stickers).count();
        self.count.set_text(&if section.key == Key::Everything && ready < section.count {
            format!("{ready} / {}", section.count)
        } else if section.count > 0 {
            section.count.to_string()
        } else {
            String::new()
        });
        self.show_marks(section);
        self.more.set_visible(view.manner.select.is_some() && matches!(section.key, Key::Pack(_) | Key::Folder(_))
            && !acts(&section.about(None), true, view.client.has(feature::PACK_ALIASES)).is_empty());
        if section.is_archived { self.root.add_css_class("put-away") } else { self.root.remove_css_class("put-away") }
        *self.shown.borrow_mut() = Some(section.clone());
    }

    fn show_marks(&self, section: &Section) {
        let networks = |marks: &[(Protocol, MarkButton)]| marks.iter().map(|(network, _)| *network).collect::<Vec<_>>();
        if networks(&self.marks.borrow()) != section.marks.iter().map(|mark| mark.network).collect::<Vec<_>>() {
            for (_, mark) in self.marks.take() {
                self.line.remove(&mark.button);
            }
            for mark in &section.marks {
                let button = MarkButton::new();
                let (network, view, weak) = (mark.network, self.view.clone(), self.root.downgrade());
                button.button.connect_clicked(move |_| {
                    if let (Some(view), Some(root)) = (view.upgrade(), weak.upgrade()) {
                        view.tap_mark(&root, network);
                    }
                });
                self.line.append(&button.button);
                self.marks.borrow_mut().push((mark.network, button));
            }
        }
        for (mark, (_, button)) in section.marks.iter().zip(self.marks.borrow().iter()) {
            button.show(mark);
        }
    }
}

/// Has a long press and the other button of a mouse open the menu of a widget.
/// `open` tells whether there is one.
fn on_menu(widget: &impl IsA<gtk::Widget>, open: impl Fn(f64, f64) -> bool + 'static) {
    let open = Rc::new(open);
    let long_press = gtk::GestureLongPress::new();
    let press = open.clone();
    long_press.connect_pressed(move |gesture, x, y| {
        if press(x, y) {
            gesture.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    widget.add_controller(long_press);
    let right_click = gtk::GestureClick::new();
    right_click.set_button(gdk::BUTTON_SECONDARY);
    right_click.connect_pressed(move |gesture, _, x, y| {
        if open(x, y) {
            gesture.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    widget.add_controller(right_click);
}

/// A part of a section on screen, and what of it is not here.
struct Lying {
    title: Option<gtk::Label>,
    grid: Grid,
    lacking: Vec<(String, Range<usize>)>,
}

/// A section on screen.
struct Block {
    section: Section,
    root: gtk::Box,
    heading: Rc<Heading>,
    /// Some of it could not be downloaded.
    failure: gtk::Button,
    parts: Vec<Lying>,
}

impl Block {
    /// Whether another state of the section goes in the same widgets.
    fn fits(&self, section: &Section) -> bool {
        let titles = |section: &Section| section.parts.iter().map(|part| (part.pack.clone(), part.title.clone())).collect::<Vec<_>>();
        self.section.key == section.key && titles(&self.section) == titles(section)
    }

    /// Where it begins and where its stickers do.
    fn begins(&self, column: &gtk::Box) -> Option<(f64, f64)> {
        let top = self.root.compute_bounds(column)?.y() as f64;
        Some((top, top + if self.heading.root.is_visible() { self.heading.root.height() as f64 } else { 0.0 }))
    }
}

pub struct StickerView {
    /// The heading and the rest under it.
    pub root: gtk::Box,
    /// Where the heading is that stays. There is room beside it.
    pub top: gtk::Box,
    head: Rc<Heading>,
    pages: gtk::Stack,
    scroller: gtk::ScrolledWindow,
    column: gtk::Box,
    blocks: RefCell<Vec<Block>>,
    manner: Manner,
    client: Client,
    toast: Toast,
    undoable: Undoable,
    accounts: RefCell<Vec<Account>>,
    folders: RefCell<Vec<(String, String)>>,
    /// The networks of a sticker are marked on it.
    badges: Cell<bool>,
    /// The ids of those that are selected, while some can be.
    selected: RefCell<Option<HashSet<String>>>,
    /// The section whose stickers are on top, which the heading that stays
    /// names, and the one that is gone to: the last ones never get that high.
    on_top: RefCell<Option<Key>>,
    current: RefCell<Option<Key>>,
    /// A section that was asked for, and how far down that went. Near the end
    /// the section on top is another one.
    aimed: RefCell<Option<(Key, f64)>>,
    /// Where it has to be once what is new is laid out.
    due: RefCell<Option<(Key, Spot)>>,
    looking: Cell<bool>,
    bringing: RefCell<Bringing>,
    /// Packs asked for once more, and marks whose reason was told.
    again: RefCell<HashSet<String>>,
    told: RefCell<HashSet<(Key, Protocol)>>,
    thumbs: RefCell<HashMap<String, gdk::Texture>>,
    icons: RefCell<HashMap<String, gdk::Texture>>,
    waiting: RefCell<Vec<(glib::WeakRef<gtk::Picture>, Rc<Sticker>)>>,
    decoding: Cell<u32>,
    me: Weak<StickerView>,
}

/// A place in a section.
#[derive(Clone, Copy)]
enum Spot {
    /// This far below where it starts.
    Off(f64),
    /// Where its stickers start, under its heading.
    Stickers,
}

impl StickerView {
    /// `empty` is what stands there while there is nothing to show.
    pub fn new(client: Client, toast: Toast, undoable: Undoable, empty: &impl IsA<gtk::Widget>, manner: Manner) -> Rc<StickerView> {
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&column));
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&top);
        let pages = gtk::Stack::new();
        pages.add_named(&scroller, Some("stickers"));
        pages.add_named(empty, Some("empty"));
        root.append(&pages);
        let (blocks, accounts, folders, badges, selected, on_top, current, aimed) = Default::default();
        let (due, looking, bringing, again, told, thumbs, icons, waiting) = Default::default();
        let this = Rc::new_cyclic(|me: &Weak<StickerView>| StickerView {
            root,
            top,
            head: Heading::new(me),
            pages,
            scroller,
            column,
            blocks,
            manner,
            client,
            toast,
            undoable,
            accounts,
            folders,
            badges,
            selected,
            current,
            aimed,
            on_top,
            due,
            looking,
            bringing,
            again,
            told,
            thumbs,
            icons,
            waiting,
            decoding: Cell::new(0),
            me: me.clone(),
        });
        this.head.root.set_hexpand(true);
        // What stands beside it stays at the side also when it is not there.
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        head.set_hexpand(true);
        head.append(&this.head.root);
        this.top.append(&head);
        let adjustment = this.scroller.vadjustment();
        let weak = this.me.clone();
        adjustment.connect_value_changed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.look_soon();
            }
        });
        // There is more or less of it, or it has another height.
        let weak = this.me.clone();
        adjustment.connect_changed(move |adjustment| {
            let Some(this) = weak.upgrade() else { return };
            if let Some((key, spot)) = this.due.take()
                && let Some(to) = this.measured(&key, spot)
            {
                adjustment.set_value(to);
                if let Some((_, value)) = this.aimed.borrow_mut().as_mut() {
                    *value = adjustment.value();
                }
            }
            this.look_soon();
        });
        let weak = this.me.clone();
        this.scroller.connect_map(move |_| {
            if let Some(this) = weak.upgrade() {
                this.look_soon();
            }
        });
        this
    }

    fn side(&self) -> i32 {
        if fit::is_wide() { self.manner.sides.1 } else { self.manner.sides.0 }
    }

    /// The window became a phone's, or no longer is one.
    pub fn refit(&self) {
        for block in self.blocks.borrow().iter() {
            block.parts.iter().for_each(|part| part.grid.set_side(self.side()));
        }
        self.look_soon();
    }

    /// The ids of all the stickers that are shown, each once.
    pub fn stickers(&self) -> Vec<String> {
        let blocks = self.blocks.borrow();
        let all = blocks.iter().flat_map(|block| &block.section.parts).flat_map(Part::stickers).map(|sticker| &sticker.id);
        let mut seen = HashSet::new();
        all.filter(|id| seen.insert(*id)).cloned().collect()
    }

    /// Whether there is such a section now.
    pub fn has(&self, key: &Key) -> bool {
        self.blocks.borrow().iter().any(|block| block.section.key == *key)
    }

    pub fn current(&self) -> Option<Key> {
        self.current.borrow().clone()
    }

    /// Shows the library as it is wanted. What is in sight stays where it is,
    /// unless something else is looked at now (`anew`).
    pub fn show(&self, library: &Library, view: &View, badges: bool, anew: bool) {
        let sections = library.sections(view);
        self.bringing.borrow_mut().look_at(library);
        *self.accounts.borrow_mut() = view.accounts.to_vec();
        *self.folders.borrow_mut() = library.own_folders();
        self.thumbs.borrow_mut().retain(|id, _| library.stickers().iter().any(|sticker| sticker.id == *id));
        if self.badges.replace(badges) != badges {
            self.drop_cells();
        }
        let adjustment = self.scroller.vadjustment();
        // A line more in what is above must not put another sticker under the
        // finger.
        let anchor = if anew || adjustment.value() <= 0.0 { None } else { self.anchor(adjustment.value()) };
        let mut old = self.blocks.take();
        let mut blocks: Vec<Block> = Vec::new();
        for section in sections {
            let kept = old.iter().position(|block| block.fits(&section)).map(|at| old.remove(at));
            let mut block = match kept {
                Some(block) => block,
                None => self.build(&section),
            };
            self.update(&mut block, section);
            if block.root.parent().is_none() {
                self.column.append(&block.root);
            }
            self.column.reorder_child_after(&block.root, blocks.last().map(|block| &block.root));
            // The one that stays says it of the first.
            block.heading.root.set_visible(!blocks.is_empty() && !block.section.is_headless);
            blocks.push(block);
        }
        old.iter().for_each(|block| self.column.remove(&block.root));
        self.pages.set_visible_child_name(if blocks.is_empty() { "empty" } else { "stickers" });
        *self.blocks.borrow_mut() = blocks;
        self.show_failures();
        if anew {
            self.aimed.take();
            self.due.take();
            adjustment.set_value(0.0);
        } else if let Some((key, off)) = anchor {
            self.reach(&key, Spot::Off(off));
        }
        self.look();
        self.look_soon();
    }

    /// The section in sight, and how far down in it this is.
    fn anchor(&self, value: f64) -> Option<(Key, f64)> {
        let blocks = self.blocks.borrow();
        let begins = |block: &Block| Some((block.section.key.clone(), block.begins(&self.column)?.0));
        let (key, top) = blocks.iter().filter_map(begins).take_while(|(_, top)| *top <= value).last()?;
        Some((key, value - top))
    }

    fn width(&self) -> i32 {
        self.scroller.hadjustment().page_size() as i32
    }

    /// How far down a spot of a section is. What is new has no place before it
    /// is laid out, but its height is known.
    fn measured(&self, key: &Key, spot: Spot) -> Option<f64> {
        let (blocks, width) = (self.blocks.borrow(), self.width());
        let height = |widget: &gtk::Box| widget.measure(gtk::Orientation::Vertical, width).0;
        let at = blocks.iter().position(|block| block.section.key == *key)?;
        let above: i32 = blocks[..at].iter().map(|block| height(&block.root)).sum();
        Some(match spot {
            Spot::Off(off) => above as f64 + off,
            Spot::Stickers => (above + height(&blocks[at].heading.root)) as f64,
        })
    }

    /// Scrolls there, now or as soon as everything is in its place.
    fn reach(&self, key: &Key, spot: Spot) {
        let adjustment = self.scroller.vadjustment();
        let width = self.width();
        let all = if width > 0 { self.column.measure(gtk::Orientation::Vertical, width).0 as f64 } else { f64::MAX };
        let is_laid_out = (all.max(adjustment.page_size()) - adjustment.upper()).abs() < 1.0;
        *self.due.borrow_mut() = (!is_laid_out).then(|| (key.clone(), spot));
        if width > 0
            && let Some(to) = self.measured(key, spot).filter(|to| (to - adjustment.value()).abs() >= 1.0)
        {
            adjustment.set_value(to);
        }
    }

    fn build(&self, section: &Section) -> Block {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let heading = Heading::new(&self.me);
        root.append(&heading.root);
        let failure = gtk::Button::with_label(tr("Could not download. Tap to try again"));
        if let Some(label) = failure.child().and_downcast::<gtk::Label>() {
            label.set_wrap(true);
        }
        failure.add_css_class("flat");
        failure.set_visible(false);
        let (weak, key) = (self.me.clone(), section.key.clone());
        failure.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.try_again(&key);
            }
        });
        root.append(&failure);
        let mut parts = Vec::new();
        for (at, part) in section.parts.iter().enumerate() {
            let title = part.title.as_ref().map(|_| {
                let label = gtk::Label::new(None);
                label.set_xalign(0.0);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                for class in ["caption", "dim-label", "sticker-subheading"] {
                    label.add_css_class(class);
                }
                let (weak, key) = (self.me.clone(), section.key.clone());
                let of = label.downgrade();
                on_menu(&label, move |x, y| {
                    let (Some(this), Some(label)) = (weak.upgrade(), of.upgrade()) else { return false };
                    let about = {
                        let blocks = this.blocks.borrow();
                        let block = blocks.iter().find(|block| block.section.key == key);
                        block.and_then(|block| Some(block.section.about(Some(block.section.parts.get(at)?))))
                    };
                    about.is_some_and(|about| this.menu(about, &label, x, y))
                });
                root.append(&label);
                label
            });
            let weak = self.me.clone();
            let grid = Grid::new(self.side(), move || {
                if let Some(this) = weak.upgrade() {
                    this.look_soon();
                }
            });
            root.append(&grid);
            parts.push(Lying { title, grid, lacking: part.lacking() });
        }
        if section.is_headless {
            root.add_css_class("sticker-rest");
        }
        Block { section: section.clone(), root, heading, failure, parts }
    }

    /// Has the widgets of a section show another state of it. Cells whose
    /// sticker did not change stay.
    fn update(&self, block: &mut Block, section: Section) {
        block.heading.show(&section);
        for ((lying, old), part) in block.parts.iter_mut().zip(&block.section.parts).zip(&section.parts) {
            if let (Some(label), Some(title)) = (&lying.title, &part.title) {
                label.set_text(&if part.is_archived { format!("{title} · {}", tr("In the archive")) } else { title.clone() });
            }
            if part.is_archived { lying.grid.add_css_class("put-away") } else { lying.grid.remove_css_class("put-away") }
            for at in lying.grid.held() {
                // The focus is lost with the one that has it.
                let is_kept = old.tiles.get(at).zip(part.tiles.get(at)).is_some_and(|(old, new)| old.looks_like(new));
                if !is_kept {
                    lying.grid.take(at);
                }
            }
            lying.grid.set_count(part.tiles.len());
            lying.lacking = part.lacking();
        }
        block.section = section;
    }

    fn drop_cells(&self) {
        for grid in self.blocks.borrow().iter().flat_map(|block| &block.parts).map(|part| &part.grid) {
            grid.held().into_iter().for_each(|at| grid.take(at));
        }
    }

    /// Looks at what is in sight before the next picture is drawn: this may be
    /// called while things are laid out, when nothing may be added.
    fn look_soon(&self) {
        if self.looking.replace(true) {
            return;
        }
        let weak = self.me.clone();
        glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
            if let Some(this) = weak.upgrade() {
                this.looking.set(false);
                this.look();
            }
            glib::ControlFlow::Break
        });
    }

    /// Fills the places in sight, empties those far away, says what is on top
    /// and asks for the packs that are near.
    fn look(&self) {
        let adjustment = self.scroller.vadjustment();
        let (top, height) = (adjustment.value(), adjustment.page_size());
        if !self.scroller.is_mapped() || height <= 0.0 {
            // What is on top is known all the same.
            let first = self.blocks.borrow().first().map(|block| block.section.key.clone());
            return self.set_current(first.clone(), first);
        }
        let (mut places, mut current) = (Vec::new(), None);
        for block in self.blocks.borrow().iter() {
            let Some((heading, start)) = block.begins(&self.column) else { continue };
            // Its own heading is by then more out of sight than in it.
            if current.is_none() || (heading + start) / 2.0 <= top {
                current = Some(block.section.key.clone());
            }
            for (lying, part) in block.parts.iter().zip(&block.section.parts) {
                let Some(from) = lying.grid.compute_bounds(&self.column).map(|bounds| bounds.y() as f64) else { continue };
                let seen = lying.grid.between(top - height / 2.0 - from, top + height * 1.5 - from);
                self.fill(&lying.grid, part, seen);
                places.extend(lying.lacking.iter().map(|(pack, squares)| {
                    let (top, bottom) = lying.grid.span(squares);
                    Place { pack: pack.clone(), top: from + top, bottom: from + bottom }
                }));
            }
        }
        let (on_top, aimed) = (current.clone(), self.aimed.borrow().clone());
        match aimed {
            Some((key, value)) if (value - top).abs() < 1.0 => current = Some(key),
            Some(_) => drop(self.aimed.take()),
            None => {}
        }
        self.set_current(on_top, current);
        let wanted = self.bringing.borrow_mut().next(&places, top, height);
        wanted.into_iter().for_each(|pack| self.bring(pack));
    }

    fn set_current(&self, on_top: Option<Key>, key: Option<Key>) {
        {
            let blocks = self.blocks.borrow();
            let shown = blocks.iter().find(|block| Some(&block.section.key) == on_top.as_ref());
            self.head.root.set_visible(shown.is_some());
            if let Some(block) = shown {
                self.head.show(&block.section);
            }
        }
        *self.on_top.borrow_mut() = on_top;
        let changed = *self.current.borrow() != key;
        *self.current.borrow_mut() = key.clone();
        if let Some(key) = key.filter(|_| changed) {
            (self.manner.moved)(&key);
        }
    }

    /// Goes to where a section begins.
    pub fn go_to(&self, key: &Key) {
        if !self.has(key) {
            return;
        }
        self.reach(key, Spot::Stickers);
        *self.aimed.borrow_mut() = Some((key.clone(), self.scroller.vadjustment().value()));
        self.look_soon();
    }

    // The places of a grid.

    fn fill(&self, grid: &Grid, part: &Part, seen: Range<usize>) {
        for at in grid.held() {
            // Where the focus is it stays: the keyboard would lose its place.
            if !seen.contains(&at) && !grid.child(at).is_some_and(|child| child.is_focus()) {
                grid.take(at);
            }
        }
        for at in seen {
            let Some(tile) = part.tiles.get(at).filter(|_| !grid.holds(at)) else { continue };
            let cell = match tile {
                Tile::Sticker(sticker) => self.cell(sticker),
                Tile::Gap(_) => {
                    let gap = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                    gap.add_css_class("sticker-gap");
                    gap.upcast()
                }
            };
            grid.put(at, &cell);
        }
    }

    fn cell(&self, sticker: &Rc<Sticker>) -> gtk::Widget {
        let picture = gtk::Picture::new();
        picture.set_can_shrink(true);
        picture.set_content_fit(gtk::ContentFit::Contain);
        match self.thumb(&sticker.id) {
            Some(texture) => picture.set_paintable(Some(&texture)),
            None => {
                picture.add_css_class("sticker-gap");
                self.waiting.borrow_mut().push((picture.downgrade(), sticker.clone()));
                self.decode();
            }
        }
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&picture));
        if self.badges.get() && !sticker.networks.is_empty() {
            let marks = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            marks.set_halign(gtk::Align::End);
            marks.set_valign(gtk::Align::End);
            let most = if self.manner.all_networks { usize::MAX } else { 1 };
            for network in sticker.networks.iter().take(most) {
                let mark = gtk::Image::from_icon_name(network::icon(*network));
                mark.set_pixel_size(10);
                mark.add_css_class("sticker-badge");
                mark.add_css_class(&network::class_of(network.as_str()));
                marks.append(&mark);
            }
            overlay.add_overlay(&marks);
        }
        let button = gtk::Button::new();
        button.set_widget_name(&sticker.id);
        button.set_child(Some(&overlay));
        for class in ["flat", "sticker-cell"] {
            button.add_css_class(class);
        }
        let words: Vec<&str> = sticker.keywords.iter().take(3).map(String::as_str).collect();
        let said = if words.is_empty() { tr("Sticker").to_string() } else { words.join(" ") };
        button.update_property(&[gtk::accessible::Property::Label(&said)]);
        let (weak, one) = (self.me.clone(), sticker.clone());
        button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                (this.manner.tapped)(&one);
            }
        });
        let (weak, one) = (self.me.clone(), sticker.clone());
        on_menu(&button, move |_, _| {
            weak.upgrade().is_some_and(|this| {
                (this.manner.held)(&one);
                true
            })
        });
        self.show_selection(button.upcast_ref());
        button.upcast()
    }

    /// The small version of a sticker, when it is there.
    pub fn thumb(&self, id: &str) -> Option<gdk::Texture> {
        self.thumbs.borrow().get(id).cloned()
    }

    /// Decodes some of the stickers that are waited for: the last ones first,
    /// which are those in sight, and none whose place is gone.
    fn decode(&self) {
        while self.decoding.get() < DECODING {
            let Some((picture, sticker)) = self.waiting.borrow_mut().pop() else { return };
            if picture.upgrade().is_none() {
                continue;
            }
            self.decoding.set(self.decoding.get() + 1);
            let (weak, side) = (self.me.clone(), self.side() as u32 * DENSE);
            glib::spawn_future_local(async move {
                let texture = pictures::thumbnail(sticker.path.clone(), side).await;
                if let (Some(picture), Some(texture)) = (picture.upgrade(), &texture) {
                    picture.remove_css_class("sticker-gap");
                    picture.set_paintable(Some(texture));
                }
                let Some(this) = weak.upgrade() else { return };
                this.decoding.set(this.decoding.get() - 1);
                if let Some(texture) = texture {
                    this.keep(&sticker.id, texture);
                }
                this.decode();
            });
        }
    }

    fn keep(&self, id: &str, texture: gdk::Texture) {
        let mut thumbs = self.thumbs.borrow_mut();
        if thumbs.len() >= KEPT {
            // Those on show stay with their pictures.
            let mut seen = HashSet::new();
            motion::each(self.column.upcast_ref(), "sticker-cell", &mut |cell| {
                seen.insert(cell.widget_name().to_string());
            });
            thumbs.retain(|id, _| seen.contains(id));
        }
        thumbs.insert(id.to_string(), texture);
    }

    /// Has an image show an icon of a pack or of a folder.
    pub fn show_icon(&self, icon: &Icon, image: &gtk::Image) {
        let path = match icon {
            Icon::Name(name) => {
                image.set_widget_name("");
                return image.set_icon_name(Some(name));
            }
            Icon::File(path) => path.clone(),
        };
        // By the time it is decoded the image may show another one.
        image.set_widget_name(&path);
        if let Some(texture) = self.icons.borrow().get(&path) {
            return image.set_paintable(Some(texture));
        }
        image.set_icon_name(Some("confluence-sticker-symbolic"));
        let (weak, of) = (self.me.clone(), image.downgrade());
        glib::spawn_future_local(async move {
            let Some(icon) = pictures::fitted(&path, ICON).await else { return };
            if let Some(image) = of.upgrade().filter(|image| image.widget_name() == path.as_str()) {
                image.set_paintable(Some(&icon.texture));
            }
            if let Some(this) = weak.upgrade() {
                this.icons.borrow_mut().insert(path, icon.texture);
            }
        });
    }

    // What is selected.

    /// Shows which ones are selected, or that none can be now.
    pub fn select(&self, selected: Option<HashSet<String>>) {
        *self.selected.borrow_mut() = selected;
        motion::each(self.column.upcast_ref(), "sticker-cell", &mut |cell| self.show_selection(cell));
    }

    fn show_selection(&self, cell: &gtk::Widget) {
        let Some(overlay) = cell.first_child().and_downcast::<gtk::Overlay>() else { return };
        let mut check = overlay.last_child().filter(|last| last.has_css_class("person-tick"));
        let selected = self.selected.borrow();
        let Some(selected) = selected.as_ref() else {
            if let Some(check) = check {
                overlay.remove_overlay(&check);
                cell.reset_state(gtk::AccessibleState::Selected);
            }
            return;
        };
        if check.is_none() {
            let new = gtk::Image::from_icon_name("object-select-symbolic");
            new.set_halign(gtk::Align::End);
            new.set_valign(gtk::Align::Start);
            new.add_css_class("person-tick");
            new.add_css_class("over-sticker");
            overlay.add_overlay(&new);
            check = Some(new.upcast());
        }
        let is_on = selected.contains(cell.widget_name().as_str());
        if let Some(check) = check {
            if is_on { check.add_css_class("on") } else { check.remove_css_class("on") }
        }
        cell.update_state(&[gtk::accessible::State::Selected(Some(is_on))]);
    }

    // Packs that are not here yet.

    fn bring(&self, pack: String) {
        if !self.client.has(feature::PACKS) {
            return;
        }
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let failed = client.request(Request::FetchPack { pack: pack.clone() }).await.err().map(|e| explain(&e, "Could not load the stickers"));
            let Some(this) = weak.upgrade() else { return };
            if this.again.borrow_mut().remove(&pack)
                && let Some(reason) = &failed
            {
                (this.toast)(reason.clone());
            }
            this.bringing.borrow_mut().over(&pack, failed);
            this.show_failures();
            // It was the turn of the next one.
            this.look_soon();
        });
    }

    fn show_failures(&self) {
        let bringing = self.bringing.borrow();
        for block in self.blocks.borrow().iter() {
            let failed = block.parts.iter().flat_map(|part| &part.lacking).find_map(|(pack, _)| bringing.failure(pack));
            block.failure.set_visible(failed.is_some());
            block.failure.set_tooltip_text(failed.map(String::as_str));
        }
    }

    fn try_again(&self, key: &Key) {
        for block in self.blocks.borrow().iter().filter(|block| block.section.key == *key) {
            for (pack, _) in block.parts.iter().flat_map(|part| &part.lacking) {
                let mut bringing = self.bringing.borrow_mut();
                if bringing.failure(pack).is_some() {
                    bringing.again(pack);
                    self.again.borrow_mut().insert(pack.clone());
                }
            }
        }
        self.show_failures();
        self.look_soon();
    }

    // The marks of the networks.

    /// A tap on the mark of a network, in a heading.
    fn tap_mark(&self, heading: &gtk::Box, network: Protocol) {
        let section = {
            let blocks = self.blocks.borrow();
            let key = if *heading == self.head.root { self.on_top.borrow().clone() } else { None };
            let found = blocks.iter().find(|block| block.heading.root == *heading || Some(&block.section.key) == key.as_ref());
            found.map(|block| block.section.clone())
        };
        let Some(section) = section else { return };
        let Some(mark) = section.marks.iter().find(|mark| mark.network == network) else { return };
        match &mark.step {
            Step::Nothing => {}
            Step::PutOn => self.put(&section, network, true),
            Step::TakeOff => self.put(&section, network, false),
            Step::Approve(pack) => {
                let choices = [("list-add-symbolic", tr("Add in WhatsApp…").to_string(), false), ("list-remove-symbolic", tr("Do not add it").to_string(), false)];
                let (weak, section, pack) = (self.me.clone(), section.clone(), pack.clone());
                sheet::choose(heading, &choices, move |at| {
                    let Some(this) = weak.upgrade() else { return };
                    match at {
                        0 => crate::official::approve(&this.root, &pack),
                        _ => this.put(&section, network, false),
                    }
                });
            }
            Step::Tell(reason) => {
                let of = (section.key.clone(), network);
                if self.told.borrow_mut().remove(&of) {
                    return self.put(&section, network, true);
                }
                self.told.borrow_mut().insert(of);
                (self.toast)(reason.clone());
            }
            Step::Ask(title) => {
                let question = Question { title: title.clone(), body: String::new(), tick: None, accept: tr("Remove") };
                let (weak, section) = (self.me.clone(), section.clone());
                ask::ask(&self.root, question, move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.put(&section, network, false);
                    }
                });
            }
        }
    }

    /// Puts a pack or a folder on a network or takes it off. What was asked
    /// about is not offered back.
    fn put(&self, section: &Section, network: Protocol, present: bool) {
        let asked = section.marks.iter().any(|mark| mark.network == network && matches!(mark.step, Step::Ask(_)));
        let Some(request) = section.on_network(network, present) else { return };
        let back = section.on_network(network, true).filter(|_| !present && !asked);
        let gone = trf("Removed from {}", network::name_for(network, &self.accounts.borrow()));
        let (client, toast, undoable) = (self.client.clone(), self.toast.clone(), self.undoable.clone());
        glib::spawn_future_local(async move {
            if let Err(e) = client.request(request).await {
                return toast(explain(&e, CHANGE));
            }
            if let Some(back) = back {
                undoable(gone, Box::new(move || client.ask(back.clone(), CHANGE, &toast, None)));
            }
        });
    }

    // The menu of a heading.

    /// Opens the menu of a pack or a folder at a point of `from`, if it has one.
    fn menu(&self, about: About, from: &impl IsA<gtk::Widget>, x: f64, y: f64) -> bool {
        let offered = acts(&about, self.manner.select.is_some(), self.client.has(feature::PACK_ALIASES));
        if offered.is_empty() {
            return false;
        }
        let at = graphene::Point::new(x as f32, y as f32);
        let at = from.compute_point(&self.root, &at).unwrap_or(at);
        let about = Rc::new(about);
        let first = sheet::column();
        let pages = gtk::Stack::new();
        pages.set_vhomogeneous(false);
        pages.add_named(&first, Some("first"));
        if offered.contains(&Act::Move) {
            pages.add_named(&self.folders_for(&about, &pages), Some("folders"));
        }
        for act in offered {
            let (icon, label) = act.face();
            let row = sheet::row(icon, label);
            if act == Act::DeleteFolder {
                row.add_css_class("error");
            }
            let (weak, about, of) = (self.me.clone(), about.clone(), pages.downgrade());
            row.connect_clicked(move |row| {
                if act == Act::Move {
                    if let Some(pages) = of.upgrade() {
                        pages.set_visible_child_name("folders");
                        sheet::refit(&pages);
                    }
                    return;
                }
                sheet::dismiss(row);
                if let Some(this) = weak.upgrade() {
                    this.act(act, &about);
                }
            });
            first.append(&row);
        }
        sheet::open(&self.root, Some((at.x() as f64, at.y() as f64)), pages.upcast_ref(), || {});
        true
    }

    /// The second page of the menu of a pack: the folders it can go to.
    fn folders_for(&self, about: &Rc<About>, pages: &gtk::Stack) -> gtk::Box {
        let column = sheet::column();
        let back = sheet::row("go-previous-symbolic", tr("Back"));
        let of = pages.downgrade();
        back.connect_clicked(move |_| {
            if let Some(pages) = of.upgrade() {
                pages.set_visible_child_name("first");
                sheet::refit(&pages);
            }
        });
        column.append(&back);
        let add = |row: gtk::Button, folder: Option<String>| {
            let (weak, about) = (self.me.clone(), about.clone());
            row.connect_clicked(move |row| {
                sheet::dismiss(row);
                let (Some(this), Key::Pack(pack)) = (weak.upgrade(), &about.key) else { return };
                match &folder {
                    Some(folder) => this.send(Request::SetPackFolder { pack: pack.clone(), folder: folder.clone() }),
                    None => this.new_folder(pack.clone()),
                }
            });
            column.append(&row);
        };
        let folders = self.folders.borrow();
        for (id, name) in folders.iter() {
            let row = sheet::row("folder-symbolic", name);
            if about.folder.as_ref() == Some(id) {
                sheet::tick(&row);
            }
            add(row, Some(id.clone()));
        }
        add(sheet::row("folder-new-symbolic", tr("New folder…")), None);
        if folders.iter().any(|(id, _)| about.folder.as_ref() == Some(id)) {
            add(sheet::row("edit-undo-symbolic", tr("No folder")), Some(String::new()));
        }
        column
    }

    fn act(&self, act: Act, about: &About) {
        match (act, &about.key) {
            (Act::CopyLink, _) => {
                if let Some(link) = &about.link {
                    self.root.clipboard().set_text(link);
                    (self.toast)(tr("Link copied").to_string());
                }
            }
            (Act::SelectAll, _) => {
                if let Some(select) = &self.manner.select {
                    select(about.stickers.clone());
                }
            }
            (Act::RestorePack, Key::Pack(id)) => self.send(Request::SetPackAlias { pack: id.clone(), name: None }),
            (Act::RenamePack, Key::Pack(id)) => {
                let (weak, id) = (self.me.clone(), id.clone());
                ask_name(&self.root, tr("Rename in Confluence"), tr("Pack name"), &about.title, tr("Rename"), move |name| {
                    if let Some(this) = weak.upgrade() {
                        this.send(Request::SetPackAlias { pack: id.clone(), name: Some(name) });
                    }
                });
            }
            (Act::Rename, Key::Folder(id)) => {
                let name = self.folders.borrow().iter().find(|(known, _)| known == id).map(|(_, name)| name.clone());
                let (weak, id) = (self.me.clone(), id.clone());
                ask_name(&self.root, tr("Rename the folder"), tr("Name of the folder"), &name.unwrap_or_default(), tr("Rename"), move |name| {
                    if let Some(this) = weak.upgrade() {
                        this.send(Request::EditStickerFolder { id: id.clone(), name: Some(name) });
                    }
                });
            }
            (Act::DeleteFolder, Key::Folder(id)) => {
                let question = Question {
                    title: tr("Delete this folder?").to_string(),
                    body: tr("The packs go back to their own folder").to_string(),
                    tick: None,
                    accept: tr("Delete"),
                };
                let (weak, id) = (self.me.clone(), id.clone());
                ask::ask(&self.root, question, move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.send(Request::EditStickerFolder { id: id.clone(), name: None });
                    }
                });
            }
            _ => {}
        }
    }

    fn send(&self, request: Request) {
        self.client.ask(request, CHANGE, &self.toast, None);
    }

    /// Makes a folder and puts a pack in it.
    fn new_folder(&self, pack: String) {
        let weak = self.me.clone();
        ask_name(&self.root, tr("New folder"), tr("Name of the folder"), "", tr("Create"), move |name| {
            let Some(this) = weak.upgrade() else { return };
            let known: Vec<String> = this.folders.borrow().iter().map(|(id, _)| id.clone()).collect();
            let (client, toast, pack) = (this.client.clone(), this.toast.clone(), pack.clone());
            glib::spawn_future_local(async move {
                let made = match client.request(Request::EditStickerFolder { id: String::new(), name: Some(name) }).await {
                    Ok(Reply::StickerPacks { folders, .. }) => new_among(&folders, &known),
                    Ok(_) => None,
                    Err(e) => return toast(explain(&e, "Could not create the folder")),
                };
                if let Some(folder) = made {
                    client.ask(Request::SetPackFolder { pack, folder }, CHANGE, &toast, None);
                }
            });
        });
    }
}

/// The folder that was just made: the last one that was not known.
fn new_among(folders: &[StickerFolder], known: &[String]) -> Option<String> {
    let new = folders.iter().filter(|folder| !folder.fixed && !known.contains(&folder.id));
    new.max_by_key(|folder| folder.position).map(|folder| folder.id.clone())
}

/// Asks for the name of a folder or pack. `named` is told of one that is not empty.
fn ask_name(parent: &impl IsA<gtk::Widget>, title: &str, label: &str, name: &str, accept: &str, named: impl Fn(String) + 'static) {
    ask_name_checked(parent, title, label, name, accept, |s| !s.is_empty(), named);
}

pub(super) fn ask_name_checked(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    label: &str,
    name: &str,
    accept: &str,
    valid: fn(&str) -> bool,
    named: impl Fn(String) + 'static,
) {
    let alert = adw::AlertDialog::new(Some(title), None);
    let entry = adw::EntryRow::new();
    entry.set_title(label);
    entry.set_text(name);
    entry.set_activates_default(true);
    let group = adw::PreferencesGroup::new();
    group.add(&entry);
    alert.set_extra_child(Some(&group));
    alert.add_responses(&[("cancel", tr("Cancel")), ("accept", accept)]);
    alert.set_response_appearance("accept", adw::ResponseAppearance::Suggested);
    alert.set_response_enabled("accept", valid(name.trim()));
    alert.set_default_response(Some("accept"));
    alert.set_close_response("cancel");
    let weak = alert.downgrade();
    entry.connect_changed(move |entry| {
        if let Some(alert) = weak.upgrade() {
            alert.set_response_enabled("accept", valid(entry.text().trim()));
        }
    });
    let of = entry.downgrade();
    alert.connect_response(Some("accept"), move |_, _| {
        let name = of.upgrade().map(|entry| entry.text().trim().to_string()).unwrap_or_default();
        if valid(&name) {
            named(name);
        }
    });
    alert.set_focus(Some(&entry));
    alert.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_was_just_made_is_told_from_the_others() {
        let folder = |id: &str, position, fixed| StickerFolder { id: id.into(), name: None, position, fixed };
        let folders = [folder("installed", 9, true), folder("user:1", 1, false), folder("user:2", 2, false)];
        assert_eq!(new_among(&folders, &["user:1".into()]).as_deref(), Some("user:2"));
        assert_eq!(new_among(&folders, &["user:1".into(), "user:2".into()]), None);
        // Another program made one at the same time.
        assert_eq!(new_among(&folders, &[]).as_deref(), Some("user:2"));
    }
}
