//! The sticker packs of the demo account: two of its network, one of which is
//! not here until it is asked for, and one that was imported. They come after
//! `/packs` is written in any of its conversations.
//!
//! The pictures are drawn here, each from a few shapes.

use std::path::PathBuf;
use std::sync::Weak;

use anyhow::{Context, Result, anyhow};
use confluence_core::backend::HostRef;
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::*;

use crate::demo::ms;
use crate::hub::Hub;
use crate::hub::packs::NO_PACK;
use crate::packs;
use crate::stickers::SIDE;

/// Kept while the account has packs: the names of those in use, with commas.
const IN_USE: &str = "demo-packs";
/// The folder of the user, and the imported pack.
const FOLDER: &str = "For work";
const IMPORTED: &str = "Shapes";
/// What bringing one sticker takes, copying one with its pack, and any other
/// change.
const BRING: u64 = 120;
const COPY: u64 = 150;
const CHANGE: u64 = 700;

/// A sticker: the word for it, and how it is drawn.
type One = (&'static str, fn() -> Drawing);

/// A pack: its name, its title and what is in it.
struct Drawn {
    name: &'static str,
    title: &'static str,
    stickers: [One; 6],
}

const WEATHER: Drawn = Drawn {
    name: "weather",
    title: "Weather",
    stickers: [("☀️", sun), ("☁️", cloud), ("🌧️", rain), ("❄️", snow), ("⚡", lightning), ("🌙", moon)],
};
const FRUIT: Drawn = Drawn {
    name: "fruit",
    title: "Fruit",
    stickers: [("🍎", apple), ("🍊", orange), ("🍉", watermelon), ("🍇", grapes), ("🍒", cherries), ("🍋", lemon)],
};
const SHAPES: Drawn = Drawn {
    name: "shapes",
    title: IMPORTED,
    stickers: [("🔵", ball), ("🟩", square), ("🔺", triangle), ("⭐", star), ("❤️", heart), ("🍩", ring)],
};
/// Those of the network.
const THEIRS: [Drawn; 2] = [WEATHER, FRUIT];

fn id_of(drawn: &Drawn) -> String {
    format!("{}:{}", Protocol::Telegram.as_str(), id_there(drawn))
}

fn id_there(drawn: &Drawn) -> String {
    format!("demo-{}", drawn.name)
}

/// What an account of the demo can do with packs. WhatsApp takes no pack as
/// one, there or here.
pub fn caps(account: &str) -> Vec<String> {
    let is_whatsapp = account.starts_with(Protocol::Whatsapp.as_str());
    let caps = [cap::PACKS, cap::PACKS_OWN];
    caps.into_iter().filter(|name| !(is_whatsapp && *name == cap::PACKS_OWN)).map(str::to_string).collect()
}

/// The packs of one account.
#[derive(Clone)]
pub struct Packs {
    host: HostRef,
    hub: Weak<Hub>,
    account: String,
}

impl Packs {
    pub fn new(host: HostRef, hub: Weak<Hub>, account: &str) -> Self {
        Packs { host, hub, account: account.to_string() }
    }

    fn in_use(&self) -> Option<Vec<String>> {
        let names = self.host.load_secret(&self.account, IN_USE)?;
        Some(names.split(',').filter(|name| !name.is_empty()).map(str::to_string).collect())
    }

    fn is_wanted(&self) -> bool {
        self.host.settings().stickers.import
    }

    /// The account gets its packs, and the user has done something with them
    /// already.
    pub fn show(&self) {
        if self.in_use().is_none() {
            self.host.save_secret(&self.account, IN_USE, "weather,fruit");
        }
        let packs = self.clone();
        tokio::spawn(async move {
            if !packs.is_wanted() {
                return;
            }
            let made = packs.clone();
            let shown = tokio::task::spawn_blocking(move || made.tell().and_then(|()| made.import())).await;
            let shown = shown.map_err(anyhow::Error::from).and_then(|shown| shown);
            if let Err(e) = async { shown?; packs.arrange().await }.await {
                log::warn!("[demo] showing the sticker packs: {e:#}");
            }
        });
    }

    /// The account is connected, or stickers are wanted again: it says what it
    /// has.
    pub fn tell_again(&self) {
        if self.in_use().is_none() || !self.is_wanted() {
            return;
        }
        let packs = self.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(e) = packs.tell() {
                log::warn!("[demo] telling of the sticker packs: {e:#}");
            }
        });
    }

    /// The file of a picture, which is drawn when it is not there.
    fn picture(&self, name: &str, draw: fn() -> Drawing) -> Result<PathBuf> {
        let file = self.host.media_dir(&self.account).join(format!("pack-{name}.webp"));
        if !file.is_file() {
            std::fs::write(&file, painted(&draw())?).context("writing a sticker")?;
        }
        Ok(file)
    }

    fn tell_pack(&self, drawn: &Drawn, is_in_use: bool) -> Result<()> {
        let position = THEIRS.iter().position(|one| one.name == drawn.name).unwrap_or_default();
        let icon = self.picture(&format!("{}-icon", drawn.name), drawn.stickers[0].1)?;
        let pack = StickerPack {
            id: id_of(drawn),
            title: drawn.title.into(),
            short_name: Some(format!("demo_{}", drawn.name)),
            origin: Some(Protocol::Telegram),
            folder: if is_in_use { "installed" } else { packs::LOOSE }.into(),
            position: position as u32,
            count: drawn.stickers.len() as u32,
            icon: Some(icon.to_string_lossy().into_owned()),
            kind: packs::STICKERS.into(),
            ..StickerPack::default()
        };
        self.host.sync_pack(&self.account, pack);
        Ok(())
    }

    fn tell_sticker(&self, drawn: &Drawn, at: usize) -> Result<()> {
        let (word, draw) = drawn.stickers[at];
        let file = self.picture(&format!("{}-{at}", drawn.name), draw)?;
        let info = StickerInfo {
            pack: Some(drawn.title.into()),
            pack_id: Some(id_of(drawn)),
            position: at as u32,
            keywords: vec![word.into()],
            ..StickerInfo::default()
        };
        self.host.sync_sticker(&self.account, &file, info);
        Ok(())
    }

    fn tell(&self) -> Result<()> {
        let in_use = self.in_use().unwrap_or_default();
        for drawn in &THEIRS {
            self.tell_pack(drawn, in_use.iter().any(|name| name == drawn.name))?;
        }
        // Of the other one nothing is here yet.
        (0..WEATHER.stickers.len()).try_for_each(|at| self.tell_sticker(&WEATHER, at))
    }

    fn import(&self) -> Result<()> {
        for (at, (word, draw)) in SHAPES.stickers.into_iter().enumerate() {
            let file = self.picture(&format!("{}-{at}", SHAPES.name), draw)?;
            self.host.add_pack_sticker(&file, SHAPES.title);
            self.host.tag_sticker(&file, &[word.to_string()]);
        }
        Ok(())
    }

    /// Does what a user would have done: puts one pack in a folder and on
    /// WhatsApp, if that is linked, and keeps the imported one out of there. With
    /// no other network that is out of this one.
    async fn arrange(&self) -> Result<()> {
        let hub = self.hub.upgrade().context("the service is ending")?;
        let ask = async |request: Request| match hub.handle(request).await {
            Reply::Error { message } => Err(anyhow!(message)),
            reply => Ok(reply),
        };
        let named = |reply: &Reply| match reply {
            Reply::StickerPacks { folders, .. } => folders.iter().find(|f| f.name.as_deref() == Some(FOLDER)).map(|f| f.id.clone()),
            _ => None,
        };
        let known = ask(Request::ListStickerPacks).await?;
        let imported = match &known {
            Reply::StickerPacks { packs, .. } => packs.iter().find(|p| p.origin.is_none() && p.title == IMPORTED).map(|p| p.id.clone()),
            _ => None,
        };
        let folder = match named(&known) {
            Some(folder) => Some(folder),
            None => named(&ask(Request::EditStickerFolder { id: String::new(), name: Some(FOLDER.into()) }).await?),
        };
        if let Some(folder) = folder {
            ask(Request::SetPackFolder { pack: id_of(&WEATHER), folder }).await?;
        }
        let Reply::Accounts { accounts } = ask(Request::ListAccounts).await? else { return Ok(()) };
        let is_whatsapp = |a: &Account| a.protocol == Protocol::Whatsapp && a.state == AccountState::Online;
        let whatsapp = accounts.iter().any(is_whatsapp).then_some(Protocol::Whatsapp);
        let own = accounts.iter().find(|a| a.id == self.account).map(|a| a.protocol);
        let to = |pack: String, network, present| Request::SetPackNetwork { pack: Some(pack), folder: None, network, present };
        if let Some(network) = whatsapp {
            ask(to(id_of(&WEATHER), network, true)).await?;
        }
        if let (Some(pack), Some(network)) = (imported, whatsapp.or(own)) {
            ask(to(pack, network, false)).await?;
        }
        Ok(())
    }

    // What the service asks of the network.

    fn known(&self, id: &str) -> Result<&'static Drawn> {
        const PACKS: &[Drawn] = &THEIRS;
        PACKS.iter().find(|drawn| id_there(drawn) == id).filter(|_| self.in_use().is_some()).ok_or_else(|| anyhow!(NO_PACK))
    }

    pub async fn fetch(&self, id: &str) -> Result<()> {
        let drawn = self.known(id)?;
        if !self.is_wanted() {
            return Ok(());
        }
        for at in 0..drawn.stickers.len() {
            tokio::time::sleep(ms(BRING)).await;
            let packs = self.clone();
            tokio::task::spawn_blocking(move || packs.tell_sticker(drawn, at)).await??;
        }
        Ok(())
    }

    pub async fn install(&self, id: &str, installed: bool) -> Result<()> {
        let drawn = self.known(id)?;
        tokio::time::sleep(ms(CHANGE)).await;
        let mut in_use = self.in_use().unwrap_or_default();
        in_use.retain(|name| name != drawn.name);
        if installed {
            in_use.push(drawn.name.into());
        }
        self.host.save_secret(&self.account, IN_USE, &in_use.join(","));
        self.tell_pack(drawn, installed)
    }

    pub async fn mirror(&self, pack: &StickerPack, stickers: &[Sticker]) -> Result<String> {
        for _ in stickers {
            tokio::time::sleep(ms(COPY)).await;
        }
        // Another copy of the same pack takes the place of the one before.
        Ok(format!("demo-copy-of-{}", pack.id))
    }

    pub async fn unmirror(&self) -> Result<()> {
        tokio::time::sleep(ms(CHANGE)).await;
        Ok(())
    }
}

/// How far a point is from a shape, inside it less than nothing. The middle of
/// the picture is 0, 0, and its edges are at 256.
type Shape = Box<dyn Fn(f32, f32) -> f32>;
/// Shapes and their colours, each on top of the one before.
type Drawing = Vec<(Shape, [u8; 3])>;

const YELLOW: [u8; 3] = [248, 206, 70];
const ORANGE: [u8; 3] = [255, 143, 46];
const RED: [u8; 3] = [224, 54, 62];
const GREEN: [u8; 3] = [74, 168, 88];
const BROWN: [u8; 3] = [122, 82, 48];
const BLUE: [u8; 3] = [75, 141, 224];
const PALE: [u8; 3] = [206, 220, 238];
const PURPLE: [u8; 3] = [130, 80, 186];
const DARK: [u8; 3] = [52, 44, 52];
/// The white edge around a sticker.
const EDGE: f32 = 14.0;

fn disc(x: f32, y: f32, radius: f32) -> Shape {
    Box::new(move |px, py| (px - x).hypot(py - y) - radius)
}

/// A line with round ends.
fn line((ax, ay): (f32, f32), (bx, by): (f32, f32), width: f32) -> Shape {
    Box::new(move |px, py| {
        let (dx, dy) = (bx - ax, by - ay);
        let along = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (px - ax - dx * along).hypot(py - ay - dy * along) - width
    })
}

/// A box with round corners.
fn block(x: f32, y: f32, width: f32, height: f32, round: f32) -> Shape {
    Box::new(move |px, py| {
        let (dx, dy) = ((px - x).abs() - width + round, (py - y).abs() - height + round);
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - round
    })
}

/// A shape with these corners, rounded.
fn corners(points: Vec<(f32, f32)>, round: f32) -> Shape {
    Box::new(move |px, py| {
        let (mut near, mut side) = (f32::MAX, 1.0);
        let mut last = points[points.len() - 1];
        for &(x, y) in &points {
            let (ex, ey, wx, wy) = (last.0 - x, last.1 - y, px - x, py - y);
            let along = ((wx * ex + wy * ey) / (ex * ex + ey * ey)).clamp(0.0, 1.0);
            near = near.min((wx - ex * along).hypot(wy - ey * along));
            let cuts = [py >= y, py < last.1, ex * wy > ey * wx];
            if cuts.iter().all(|c| *c) || cuts.iter().all(|c| !c) {
                side = -side;
            }
            last = (x, y);
        }
        side * near - round
    })
}

fn all_of(shapes: Vec<Shape>) -> Shape {
    Box::new(move |x, y| shapes.iter().map(|shape| shape(x, y)).fold(f32::MAX, f32::min))
}

fn both(a: Shape, b: Shape) -> Shape {
    Box::new(move |x, y| a(x, y).max(b(x, y)))
}

fn without(a: Shape, b: Shape) -> Shape {
    Box::new(move |x, y| a(x, y).max(-b(x, y)))
}

/// A leaf that lies on its side.
fn leaf(x: f32, y: f32) -> Shape {
    both(disc(x, y - 52.0, 76.0), disc(x, y + 52.0, 76.0))
}

/// `count` lines around the middle.
fn rays(count: u32, from: f32, to: f32, width: f32) -> Shape {
    let turns = (0..count).map(|n| (std::f32::consts::TAU * n as f32 / count as f32).sin_cos());
    all_of(turns.map(|(sin, cos)| line((cos * from, sin * from), (cos * to, sin * to), width)).collect())
}

fn puff(y: f32) -> Shape {
    all_of(vec![disc(-84.0, y + 22.0, 66.0), disc(-4.0, y - 26.0, 92.0), disc(90.0, y + 18.0, 70.0), block(0.0, y + 54.0, 140.0, 36.0, 34.0)])
}

fn sun() -> Drawing {
    vec![(rays(10, 150.0, 205.0, 15.0), ORANGE), (disc(0.0, 0.0, 118.0), YELLOW)]
}

fn cloud() -> Drawing {
    vec![(puff(0.0), PALE)]
}

fn rain() -> Drawing {
    let drop = |x: f32, y: f32| line((x, y), (x - 20.0, y + 52.0), 13.0);
    vec![(all_of(vec![drop(-70.0, 70.0), drop(10.0, 100.0), drop(90.0, 70.0)]), BLUE), (puff(-60.0), PALE)]
}

fn snow() -> Drawing {
    let twigs = (0..6).flat_map(|n| {
        let turn = std::f32::consts::TAU * n as f32 / 6.0;
        [-0.6_f32, 0.6].map(move |bend| {
            let ((sin, cos), (tip_sin, tip_cos)) = (turn.sin_cos(), (turn + bend).sin_cos());
            line((cos * 110.0, sin * 110.0), (cos * 110.0 + tip_cos * 62.0, sin * 110.0 + tip_sin * 62.0), 12.0)
        })
    });
    vec![(all_of(twigs.chain([rays(6, 0.0, 195.0, 13.0)]).collect()), [112, 176, 240])]
}

fn lightning() -> Drawing {
    let bolt = vec![(20.0, 10.0), (-62.0, 112.0), (-8.0, 112.0), (-34.0, 206.0), (66.0, 82.0), (10.0, 82.0), (52.0, 10.0)];
    vec![(puff(-60.0), [150, 164, 190]), (corners(bolt, 6.0), YELLOW)]
}

fn moon() -> Drawing {
    vec![
        (without(disc(-10.0, 0.0, 178.0), disc(74.0, -36.0, 146.0)), YELLOW),
        (all_of(vec![disc(78.0, -60.0, 16.0), disc(128.0, 26.0, 11.0)]), PALE),
    ]
}

fn apple() -> Drawing {
    vec![
        (line((0.0, -92.0), (14.0, -178.0), 11.0), BROWN),
        (leaf(74.0, -150.0), GREEN),
        (all_of(vec![disc(-56.0, 24.0, 116.0), disc(56.0, 24.0, 116.0), disc(0.0, 74.0, 104.0)]), RED),
        (disc(-92.0, -18.0, 22.0), [243, 128, 128]),
    ]
}

fn orange() -> Drawing {
    vec![
        (leaf(56.0, -168.0), GREEN),
        (disc(0.0, 20.0, 158.0), ORANGE),
        (disc(0.0, -112.0, 12.0), BROWN),
        (all_of(vec![disc(-70.0, 0.0, 7.0), disc(-34.0, 70.0, 7.0), disc(56.0, 40.0, 7.0), disc(20.0, -30.0, 7.0)]), [226, 116, 26]),
    ]
}

fn watermelon() -> Drawing {
    let slice = |radius: f32| both(disc(0.0, -84.0, radius), block(0.0, 130.0, 300.0, 214.0, 0.0));
    let seed = |x: f32, y: f32| line((x, y), (x * 1.06, y + 16.0), 8.0);
    vec![
        (slice(220.0), GREEN),
        (slice(194.0), [214, 240, 200]),
        (slice(178.0), [240, 84, 92]),
        (all_of(vec![seed(-92.0, -44.0), seed(-32.0, -44.0), seed(32.0, -44.0), seed(92.0, -44.0), seed(-54.0, 14.0), seed(54.0, 14.0), seed(0.0, 34.0)]), DARK),
    ]
}

fn grapes() -> Drawing {
    let rows = [(-54.0, 4), (14.0, 3), (82.0, 2), (150.0, 1)];
    let bunch = rows.into_iter().flat_map(|(y, count)| (0..count).map(move |n| disc((n as f32 - (count - 1) as f32 / 2.0) * 78.0, y, 42.0)));
    vec![(line((0.0, -92.0), (10.0, -180.0), 11.0), BROWN), (leaf(66.0, -132.0), GREEN), (all_of(bunch.collect()), PURPLE)]
}

fn cherries() -> Drawing {
    let stems = all_of(vec![line((-74.0, 60.0), (24.0, -166.0), 9.0), line((86.0, 40.0), (24.0, -166.0), 9.0)]);
    vec![
        (stems, GREEN),
        (leaf(84.0, -160.0), [104, 190, 104]),
        (all_of(vec![disc(-80.0, 96.0, 76.0), disc(92.0, 76.0, 76.0)]), RED),
        (all_of(vec![disc(-106.0, 70.0, 15.0), disc(66.0, 50.0, 15.0)]), [243, 128, 128]),
    ]
}

fn lemon() -> Drawing {
    let whole = all_of(vec![both(disc(0.0, -90.0, 226.0), disc(0.0, 90.0, 226.0)), line((-190.0, 0.0), (190.0, 0.0), 26.0)]);
    vec![(leaf(60.0, -152.0), GREEN), (whole, [250, 220, 60]), (line((-96.0, -44.0), (-40.0, -78.0), 12.0), [255, 242, 168])]
}

fn ball() -> Drawing {
    vec![(disc(0.0, 0.0, 178.0), BLUE), (disc(-64.0, -70.0, 34.0), [168, 204, 246])]
}

fn square() -> Drawing {
    vec![(block(0.0, 0.0, 166.0, 166.0, 30.0), GREEN)]
}

fn triangle() -> Drawing {
    vec![(corners(vec![(0.0, -150.0), (164.0, 128.0), (-164.0, 128.0)], 24.0), ORANGE)]
}

fn star() -> Drawing {
    let points = (0..10).map(|n| {
        let ((sin, cos), far) = ((std::f32::consts::PI * n as f32 / 5.0).sin_cos(), if n % 2 == 0 { 196.0 } else { 92.0 });
        (sin * far, 14.0 - cos * far)
    });
    vec![(corners(points.collect(), 14.0), YELLOW)]
}

fn heart() -> Drawing {
    let tip = corners(vec![(-140.0, 10.0), (0.0, -40.0), (140.0, 10.0), (0.0, 160.0)], 24.0);
    vec![(all_of(vec![disc(-78.0, -46.0, 96.0), disc(78.0, -46.0, 96.0), tip]), RED)]
}

fn ring() -> Drawing {
    vec![(without(disc(0.0, 0.0, 184.0), disc(0.0, 0.0, 78.0)), PURPLE)]
}

/// Paints that on a transparent square, with a white edge around all of it.
fn painted(drawing: &Drawing) -> Result<Vec<u8>> {
    let mut canvas = image::RgbaImage::new(SIDE, SIDE);
    let middle = SIDE as f32 / 2.0;
    for (x, y, pixel) in canvas.enumerate_pixels_mut() {
        let (x, y) = (x as f32 + 0.5 - middle, y as f32 + 0.5 - middle);
        let far: Vec<f32> = drawing.iter().map(|(shape, _)| shape(x, y)).collect();
        // The part of the pixel that is inside.
        let inside = |far: f32| (0.5 - far).clamp(0.0, 1.0);
        let whole = inside(far.iter().copied().fold(f32::MAX, f32::min) - EDGE);
        if whole == 0.0 {
            continue;
        }
        let mut colour = [255.0_f32; 3];
        for (far, (_, paint)) in far.iter().zip(drawing) {
            let part = inside(*far);
            colour.iter_mut().zip(paint).for_each(|(under, over)| *under += (*over as f32 - *under) * part);
        }
        *pixel = image::Rgba([colour[0] as u8, colour[1] as u8, colour[2] as u8, (whole * 255.0) as u8]);
    }
    crate::stickers::encoded(&canvas)
}

#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::hub::lock;
    use crate::hub::tests::{Fake, hub, link, login, set, until};
    use crate::stickers::tests::ENV;

    async fn say(hub: &Arc<Hub>, account: &str, body: &str) {
        let request = Request::SendText { account: account.into(), chat: "ana".into(), body: body.into(), reply_to: None };
        assert!(matches!(hub.handle(request).await, Reply::Sent { .. }));
    }

    async fn packs(hub: &Hub) -> (Vec<StickerPack>, Vec<StickerFolder>) {
        let Reply::StickerPacks { packs, folders, .. } = hub.handle(Request::ListStickerPacks).await else { panic!() };
        (packs, folders)
    }

    /// Asks for something about packs, which must work.
    async fn ask(hub: &Hub, request: serde_json::Value) {
        let reply = hub.handle(serde_json::from_value(request).unwrap()).await;
        assert!(!matches!(reply, Reply::Error { .. }), "{reply:?}");
    }

    /// Waits until a pack is like that on a network.
    async fn is_on(hub: &Hub, pack: &str, network: Protocol, state: PackState) -> StickerPack {
        for _ in 0..600 {
            let found = packs(hub).await.0.into_iter().find(|p| p.title == pack);
            if let Some(found) = found.filter(|p| p.on.iter().any(|on| on.network == network && on.state == state)) {
                return found;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("{pack} is not {state:?}: {:?}", packs(hub).await.0);
    }

    #[test]
    fn every_picture_is_another() {
        let all = [&WEATHER, &FRUIT, &SHAPES].into_iter().flat_map(|drawn| drawn.stickers);
        let mut seen = std::collections::HashSet::new();
        for (word, draw) in all {
            let picture = painted(&draw()).unwrap();
            let pixels = image::load_from_memory(&picture).unwrap().to_rgba8();
            assert_eq!((pixels.width(), pixels.get_pixel(0, 0)[3]), (SIDE, 0), "{word}");
            // Nothing is cut off at the edges.
            let last = SIDE - 1;
            assert!((0..SIDE).all(|n| [(n, 0), (n, last), (0, n), (last, n)].iter().all(|(x, y)| pixels.get_pixel(*x, *y)[3] == 0)), "{word}");
            assert!(pixels.pixels().filter(|p| p[3] == 255).count() > 20_000 && seen.insert(picture), "{word}");
        }
    }

    #[tokio::test]
    async fn the_demo_has_packs_when_it_is_told() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("demo-packs");
        let account = login(&hub).await;
        until("the connection", || hub.account(&account).is_some_and(|a| a.state == AccountState::Online)).await;
        assert!(hub.account(&account).unwrap().caps.iter().any(|name| name == cap::PACKS_OWN));
        assert!(packs(&hub).await.0.is_empty());
        set(&hub, json!({"stickers": {"import": false}})).await.unwrap();
        say(&hub, &account, "/packs").await;
        tokio::time::sleep(ms(1000)).await;
        assert!(packs(&hub).await.0.is_empty());
        set(&hub, json!({"stickers": {"import": true}})).await.unwrap();
        until("the packs", || lock(&hub.store).stickers().unwrap().len() == 6).await;

        // With no other network the imported one is out of this.
        say(&hub, &account, "/packs").await;
        let shapes = is_on(&hub, "Shapes", Protocol::Demo, PackState::Excluded).await;
        assert_eq!((shapes.have, shapes.folder.as_str(), shapes.origin), (6, "imported", None));
        let (all, folders) = packs(&hub).await;
        let shown: Vec<_> = all.iter().map(|p| (p.title.as_str(), p.have, p.count, p.origin)).collect();
        let telegram = Some(Protocol::Telegram);
        assert_eq!(shown, [("Weather", 6, 6, telegram), ("Fruit", 0, 6, telegram), ("Shapes", 6, 6, None)]);
        assert!(all.iter().all(|p| p.icon.is_some() && p.on.len() == 1));
        let ids: Vec<_> = folders.iter().map(|f| f.id.as_str()).collect();
        assert_eq!((ids[..2].to_vec(), folders[2].name.as_deref(), folders.len()), (vec!["installed", "imported"], Some(FOLDER), 3));
        assert_eq!(all[0].folder, folders[2].id);

        // The other pack comes sticker by sticker, and can go and come back.
        let fruit = &all[1].id;
        ask(&hub, json!({"method": "fetch_pack", "pack": fruit})).await;
        assert_eq!(packs(&hub).await.0[1].have, 6);
        let on = |present: bool| json!({"method": "set_pack_network", "pack": fruit, "network": "demo", "present": present});
        ask(&hub, on(false)).await;
        assert_eq!(is_on(&hub, "Fruit", Protocol::Demo, PackState::Excluded).await.have, 6);
        ask(&hub, on(true)).await;
        is_on(&hub, "Fruit", Protocol::Demo, PackState::Native).await;
        // Told again, nothing is there twice.
        say(&hub, &account, "/packs").await;
        tokio::time::sleep(ms(1000)).await;
        let (all, folders) = packs(&hub).await;
        assert_eq!((all.len(), folders.len(), hub.sticker_list().unwrap().len()), (3, 3, 18));
        assert!(hub.sticker_list().unwrap().iter().all(|s| s.keywords.len() == 1 && s.pack_id.is_some()));
    }

    #[tokio::test]
    async fn one_is_copied_to_whatsapp_and_one_is_out_of_it() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("demo-packs-copied");
        tokio::spawn(hub.clone().sync_worker());
        let account = login(&hub).await;
        until("the connection", || hub.account(&account).is_some_and(|a| a.state == AccountState::Online)).await;
        link(&hub, "whatsapp-1", Protocol::Whatsapp, Some(Arc::new(Fake::default())));
        say(&hub, &account, "/packs").await;
        let weather = is_on(&hub, "Weather", Protocol::Whatsapp, PackState::Copied).await;
        assert_eq!(weather.on.iter().map(|on| (on.state, on.count)).collect::<Vec<_>>(), [(PackState::Native, 6), (PackState::Copied, 6)]);
        is_on(&hub, "Shapes", Protocol::Whatsapp, PackState::Excluded).await;
        // The demo takes one as one, WhatsApp does not.
        assert!(caps("whatsapp-1") == [cap::PACKS] && caps("telegram-1").len() == 2);
        let shapes = packs(&hub).await.0[2].id.clone();
        ask(&hub, json!({"method": "set_pack_network", "pack": shapes, "network": "demo", "present": true})).await;
        is_on(&hub, "Shapes", Protocol::Demo, PackState::Working).await;
        is_on(&hub, "Shapes", Protocol::Demo, PackState::Copied).await;
        ask(&hub, json!({"method": "set_pack_network", "pack": shapes, "network": "demo", "present": false})).await;
        is_on(&hub, "Shapes", Protocol::Demo, PackState::Excluded).await;
    }
}
