//! The viewer: where the search is, what it found, and a person's verdict.

use crate::{Row, csv, rows};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, vec2};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Instant;
use vaquita::known::{Known, identify, skybot};
use vaquita::survey::{Options, Sequence};
use vaquita::view::{SIDE, Stamps};
use vaquita::{Candidate, wcs::separation};

/// Real data gave few false candidates above this (see README).
const MIN_LH: f32 = 10.0;
const BIN: usize = 4;
/// Seconds to play the whole sum.
const PLAY: f64 = 4.5;

const INK: Color32 = Color32::from_rgb(0x18, 0x27, 0x2f);
const FAINT: Color32 = Color32::from_rgb(0x4d, 0x5f, 0x67);
const TABLE: Color32 = Color32::from_rgb(0xe4, 0xea, 0xeb);
const PLATE: Color32 = Color32::from_rgb(0xf3, 0xf6, 0xf6);
const LINE: Color32 = Color32::from_rgb(0xb4, 0xc0, 0xc3);
const AMBER: Color32 = Color32::from_rgb(0xa8, 0x64, 0x00);

/// RA, Dec (degrees, J2000), V magnitude and name of the stars brighter than 4.
const STARS: &str = include_str!("stars.tsv");

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Unknown,
    Known,
    Rejected,
}

impl Kind {
    const ALL: [Self; 3] = [Self::Unknown, Self::Known, Self::Rejected];

    fn colour(self, negative: bool) -> Color32 {
        match (self, negative) {
            (Self::Unknown, true) => Color32::from_rgb(0xb8, 0x1f, 0x3c),
            (Self::Known, true) => Color32::from_rgb(0x1f, 0x55, 0xa5),
            (Self::Rejected, true) => Color32::from_rgb(0x6f, 0x7f, 0x86),
            (Self::Unknown, false) => Color32::from_rgb(0xff, 0x83, 0x98),
            (Self::Known, false) => Color32::from_rgb(0x8d, 0xb8, 0xff),
            (Self::Rejected, false) => Color32::from_rgb(0xa9, 0xb9, 0xbf),
        }
    }

    /// The shape repeats what the colour says.
    fn mark(self, p: &egui::Painter, at: Pos2, size: f32, stroke: Stroke) {
        match self {
            Self::Unknown => _ = p.circle_stroke(at, size, stroke),
            Self::Known => {
                let r = Rect::from_center_size(at, vec2(2.0 * size, 2.0 * size));
                p.rect_stroke(r, 0.0, stroke, egui::StrokeKind::Middle);
            }
            Self::Rejected => _ = p.circle_filled(at, 2.0, stroke.color),
        }
    }
}

struct Object {
    row: Row,
    kind: Kind,
    /// Catalogue name; empty when not identified.
    name: String,
    /// Known asteroids with a poor orbit that it could be.
    maybe: String,
    stamps: Option<Stamps>,
}

enum Message {
    Opened(Arc<Sequence>, (usize, usize, Vec<f32>)),
    Known(Result<Vec<Known>, String>),
    Blocks(usize, Vec<[usize; 4]>, Vec<Row>),
    Searched,
    Exposure(usize),
    Stamps(Vec<(usize, Stamps)>),
    Failed(String),
}

/// Sends messages from a worker and wakes the window up.
#[derive(Clone)]
struct Outbox(mpsc::Sender<Message>, egui::Context);

impl Outbox {
    fn send(&self, m: Message) {
        // Fails only when the window is already closed.
        _ = self.0.send(m);
        self.1.request_repaint();
    }

    fn work(&self, f: impl FnOnce(&Self) -> Result<(), String> + Send + 'static) {
        let out = self.clone();
        std::thread::spawn(move || {
            if let Err(e) = f(&out) {
                out.send(Message::Failed(e));
            }
        });
    }
}

struct Search {
    start: Instant,
    done: usize,
    blocks: Vec<[usize; 4]>,
}

struct App {
    dir: PathBuf,
    file: PathBuf,
    outbox: Outbox,
    inbox: mpsc::Receiver<Message>,
    seq: Option<Arc<Sequence>>,
    image: (usize, usize, Vec<f32>),
    known: Option<Result<Vec<Known>, String>>,
    objects: Vec<Object>,
    options: Options,
    search: Option<Search>,
    /// Exposures read so far to make the cutouts.
    cutting: Option<usize>,
    failed: Option<String>,
    selected: Option<usize>,
    /// Exposures added in the sum on screen.
    step: usize,
    playing: Option<Instant>,
    show: [bool; 3],
    negative: bool,
    portuguese: bool,
    verdicts: BTreeMap<String, String>,
    plate: Option<egui::TextureHandle>,
    /// Single exposure, sum and the three parts, and what they were made for.
    cutouts: Vec<egui::TextureHandle>,
    made_for: Option<(usize, usize, bool)>,
}

pub fn run(dir: PathBuf, file: PathBuf) -> Result<(), String> {
    let found = if file.exists() { Some(rows(&file)?) } else { None };
    let verdicts = read_verdicts(&verdict_file(&file))?;
    let viewport = egui::ViewportBuilder::default()
        .with_title("VAQUITA")
        .with_inner_size([1360.0, 860.0])
        .with_min_inner_size([980.0, 600.0]);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let app = move |cc: &eframe::CreationContext| {
        style(&cc.egui_ctx);
        let (tx, inbox) = mpsc::channel();
        let outbox = Outbox(tx, cc.egui_ctx.clone());
        let folder = dir.clone();
        outbox.work(move |out| open(&folder, out));
        let lang = ["LC_ALL", "LC_MESSAGES", "LANG"];
        let lang = lang.iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
        let mut app = App {
            dir,
            file,
            outbox,
            inbox,
            seq: None,
            image: Default::default(),
            known: None,
            objects: Vec::new(),
            options: Options { min_lh: MIN_LH, ..Default::default() },
            search: None,
            cutting: None,
            failed: None,
            selected: None,
            step: 1,
            playing: None,
            show: [true; 3],
            negative: true,
            portuguese: lang.is_some_and(|l| l.starts_with("pt")),
            verdicts,
            plate: None,
            cutouts: Vec::new(),
            made_for: None,
        };
        app.add(found.unwrap_or_default());
        Ok(Box::new(app) as Box<dyn eframe::App>)
    };
    eframe::run_native("vaquita", options, Box::new(app)).map_err(|e| e.to_string())
}

fn open(dir: &Path, out: &Outbox) -> Result<(), String> {
    let seq = Arc::new(Sequence::open(dir)?);
    out.send(Message::Opened(seq.clone(), seq.thumbnail(BIN)?));
    let (ra, dec) = seq.centre();
    out.send(Message::Known(skybot(ra, dec, seq.epoch(), 1.2, &dir.join("skybot_all.txt"))));
    Ok(())
}

fn verdict_file(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".verdicts.csv");
    name.into()
}

fn read_verdicts(path: &Path) -> Result<BTreeMap<String, String>, String> {
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let pairs = text.lines().skip(1).filter_map(|l| l.rsplit_once(','));
    Ok(pairs.map(|(k, v)| (k.into(), v.into())).collect())
}

/// Identifies a candidate in the file of verdicts.
fn key(r: &Row) -> String {
    format!("{},{},{:.1},{:.1}", r.x, r.y, r.vx, r.vy)
}

fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Light);
    ctx.all_styles_mut(|s| {
        for font in s.text_styles.values_mut() {
            font.size *= 1.12;
        }
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(12.0, 7.0);
        let v = &mut s.visuals;
        v.panel_fill = TABLE;
        v.extreme_bg_color = PLATE;
        v.override_text_color = Some(INK);
        v.selection.bg_fill = LINE;
        v.selection.stroke = Stroke::new(1.5, INK);
        v.widgets.inactive.weak_bg_fill = PLATE;
        v.widgets.inactive.bg_fill = LINE;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, INK);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    });
}

fn shade(v: f32, (lo, hi): (f32, f32), negative: bool) -> Color32 {
    if !v.is_finite() {
        return Color32::from_rgb(205, 214, 217);
    }
    let u = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    let mix = |a: f32, b: f32| (a + (b - a) * u) as u8;
    if negative {
        Color32::from_rgb(mix(243.0, 24.0), mix(246.0, 39.0), mix(246.0, 47.0))
    } else {
        Color32::from_rgb(mix(16.0, 246.0), mix(26.0, 250.0), mix(32.0, 250.0))
    }
}

fn picture(size: [usize; 2], v: &[f32], range: (f32, f32), negative: bool) -> egui::ColorImage {
    egui::ColorImage::new(size, v.iter().map(|&v| shade(v, range, negative)).collect())
}

/// "18h46m29s, −25°08′14″"
fn position(ra: f64, dec: f64) -> String {
    let (s, d) = ((ra * 240.0).floor() as u32 % 86400, (dec.abs() * 3600.0).floor() as u32);
    let sign = if dec < 0.0 { '−' } else { '+' };
    let split = |n: u32| (n / 3600, n / 60 % 60, n % 60);
    let ((h, m, s), (d, dm, ds)) = (split(s), split(d));
    format!("{h:02}h{m:02}m{s:02}s, {sign}{d:02}°{dm:02}'{ds:02}\"")
}

/// What the person did to the candidate list in this frame.
#[derive(Default)]
struct Action {
    select: Option<usize>,
    verdict: Option<&'static str>,
}

impl App {
    fn t(&self, pt: &'static str, en: &'static str) -> &'static str {
        if self.portuguese { pt } else { en }
    }

    fn number(&self, v: f64, digits: usize) -> String {
        let s = format!("{v:.digits$}");
        if self.portuguese { s.replace('.', ",") } else { s }
    }

    fn add(&mut self, found: Vec<Row>) {
        for row in found.into_iter().filter(|r| r.lh >= MIN_LH as f64) {
            let kind = if row.consistent { Kind::Unknown } else { Kind::Rejected };
            let (name, maybe) = Default::default();
            self.objects.push(Object { row, kind, name, maybe, stamps: None });
        }
        self.name();
        if self.selected.is_none() {
            self.selected = self.listed().first().copied();
        }
    }

    /// Compares the candidates with the known asteroids.
    fn name(&mut self) {
        let (Some(seq), Some(Ok(known))) = (&self.seq, &self.known) else { return };
        for o in self.objects.iter_mut().filter(|o| o.kind != Kind::Rejected) {
            let (sure, maybe) = identify(&o.row.track, known, seq.half_span());
            o.kind = if sure.is_some() { Kind::Known } else { Kind::Unknown };
            o.name = sure.map(|k| k.name.clone()).unwrap_or_default();
            o.maybe = maybe.join(", ");
        }
    }

    /// Candidates in the list, not identified first, then by LH.
    fn listed(&self) -> Vec<usize> {
        let shown = |i: &usize| {
            let k = self.objects[*i].kind;
            k != Kind::Rejected && self.show[k as usize]
        };
        let mut v: Vec<usize> = (0..self.objects.len()).filter(shown).collect();
        v.sort_by(|&a, &b| {
            let (a, b) = (&self.objects[a], &self.objects[b]);
            (a.kind as u8).cmp(&(b.kind as u8)).then(b.row.lh.total_cmp(&a.row.lh))
        });
        v
    }

    fn label(&self, i: usize) -> String {
        let o = &self.objects[i];
        if o.name.is_empty() {
            // By position, so the name survives filters, sorting and a running search.
            format!("{} {}-{}", self.t("Candidato", "Candidate"), o.row.x, o.row.y)
        } else {
            o.name.clone()
        }
    }

    fn select(&mut self, i: usize) {
        self.selected = Some(i);
        self.playing = Some(Instant::now());
    }

    fn receive(&mut self) {
        while let Ok(m) = self.inbox.try_recv() {
            match m {
                Message::Opened(seq, image) => {
                    self.step = seq.len();
                    (self.seq, self.image) = (Some(seq), image);
                    self.name();
                    if !self.objects.is_empty() {
                        self.cut();
                    }
                }
                Message::Known(k) => {
                    self.known = Some(k);
                    self.name();
                }
                Message::Blocks(done, blocks, found) => {
                    self.add(found);
                    if let Some(s) = &mut self.search {
                        (s.done, s.blocks) = (done, blocks);
                    }
                }
                Message::Searched => {
                    self.search = None;
                    self.cut();
                }
                Message::Exposure(n) => self.cutting = self.cutting.map(|c| c.max(n)),
                Message::Stamps(all) => {
                    self.cutting = None;
                    self.made_for = None;
                    for (i, s) in all {
                        self.objects[i].stamps = Some(s);
                    }
                }
                Message::Failed(e) => {
                    (self.search, self.cutting) = (None, None);
                    self.failed = Some(e);
                }
            }
        }
    }

    /// Makes the cutouts of the candidates in another thread.
    fn cut(&mut self) {
        let Some(seq) = self.seq.clone() else { return };
        let (numbers, candidates): (Vec<usize>, Vec<Candidate>) = self
            .objects
            .iter()
            .enumerate()
            .filter(|(_, o)| o.kind != Kind::Rejected)
            .map(|(i, o)| {
                let r = &o.row;
                let (x, y) = (r.x as usize, r.y as usize);
                (i, Candidate { x, y, vx: r.vx, vy: r.vy, lh: r.lh as f32, flux: 0.0 })
            })
            .unzip();
        self.cutting = Some(0);
        self.outbox.work(move |out| {
            let done = AtomicUsize::new(0);
            let tick = || out.send(Message::Exposure(done.fetch_add(1, Ordering::Relaxed) + 1));
            let stamps = seq.stamps(&candidates, tick)?;
            out.send(Message::Stamps(numbers.into_iter().zip(stamps).collect()));
            Ok(())
        });
    }

    fn start(&mut self) {
        let Some(seq) = self.seq.clone() else { return };
        self.failed = None;
        self.search = Some(Search { start: Instant::now(), done: 0, blocks: Vec::new() });
        let o = Options { area: None, null: false, ..self.options };
        let file = self.file.clone();
        self.outbox.work(move |out| {
            let found = seq.search(&o, |done, blocks, new| {
                let new = new.iter().map(Row::from).collect();
                out.send(Message::Blocks(done, blocks.to_vec(), new));
            })?;
            // Never over a file that appeared meanwhile.
            use std::io::Write;
            std::fs::File::create_new(&file)
                .and_then(|mut f| f.write_all(csv(&found).as_bytes()))
                .map_err(|e| format!("{}: {e}", file.display()))?;
            out.send(Message::Searched);
            Ok(())
        });
    }

    fn judge(&mut self, verdict: &str) {
        let Some(i) = self.selected else { return };
        let k = key(&self.objects[i].row);
        if self.verdicts.get(&k).is_some_and(|v| v == verdict) {
            self.verdicts.remove(&k);
        } else {
            self.verdicts.insert(k, verdict.into());
        }
        let mut text = String::from("x,y,vx,vy,verdict\n");
        self.verdicts.iter().for_each(|(k, v)| text += &format!("{k},{v}\n"));
        let path = verdict_file(&self.file);
        if let Err(e) = std::fs::write(&path, text) {
            self.failed = Some(format!("{}: {e}", path.display()));
        }
    }

    fn verdict(&self, i: usize) -> Option<&'static str> {
        match self.verdicts.get(&key(&self.objects[i].row))?.as_str() {
            "real" => Some(self.t("real", "real")),
            "false" => Some(self.t("falso", "false")),
            _ => Some(self.t("dúvida", "unsure")),
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let (back, next, space) = ctx.input(|i| {
            let p = |k| i.key_pressed(k);
            (p(egui::Key::ArrowLeft), p(egui::Key::ArrowRight), p(egui::Key::Space))
        });
        if back != next {
            self.walk(next);
        }
        if space {
            self.playing = if self.playing.is_some() { None } else { Some(Instant::now()) };
        }
    }

    fn walk(&mut self, forward: bool) {
        let v = self.listed();
        if v.is_empty() {
            return;
        }
        let at = v.iter().position(|&i| Some(i) == self.selected);
        let to = match at {
            Some(k) if forward => (k + 1) % v.len(),
            Some(k) => (k + v.len() - 1) % v.len(),
            None => 0,
        };
        self.select(v[to]);
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("VAQUITA").size(23.0).strong());
            let about = match &self.seq {
                Some(s) => format!(
                    "{}, {} {}",
                    self.dir.file_name().unwrap_or(self.dir.as_os_str()).to_string_lossy(),
                    s.len(),
                    self.t("poses", "exposures")
                ),
                None => self.t("Abrindo as imagens", "Opening the images").into(),
            };
            ui.label(RichText::new(about).color(FAINT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(self.t("English", "Português")).clicked() {
                    self.portuguese = !self.portuguese;
                }
                let name = self.t("Imagem em negativo", "Negative image");
                if ui.checkbox(&mut self.negative, name).changed() {
                    (self.plate, self.made_for) = (None, None);
                }
            });
        });
        ui.add_space(4.0);
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, act: &mut Action) {
        ui.add_space(4.0);
        ui.heading(self.t("Onde no céu", "Where in the sky"));
        self.sky(ui);
        ui.add_space(8.0);
        if !self.file.exists() && self.objects.is_empty() || self.search.is_some() {
            self.search_form(ui);
        }
        let names = [
            self.t("Sem identificação", "Not identified"),
            self.t("Asteroide conhecido", "Known asteroid"),
            self.t("Descartado", "Rejected"),
        ];
        for (kind, name) in Kind::ALL.into_iter().zip(names) {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.show[kind as usize], "");
                let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                kind.mark(ui.painter(), r.center(), 6.5, Stroke::new(2.2, kind.colour(true)));
                ui.label(name);
                let n = self.objects.iter().filter(|o| o.kind == kind).count();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(n.to_string());
                });
            });
        }
        ui.separator();
        let list = self.listed();
        let row = 26.0;
        let area = egui::ScrollArea::vertical().auto_shrink(false);
        area.show_rows(ui, row, list.len(), |ui, range| {
            for &i in &list[range] {
                let o = &self.objects[i];
                let size = vec2(ui.available_width(), row);
                let (r, response) = ui.allocate_exact_size(size, Sense::click());
                let on = self.selected == Some(i);
                let label = self.label(i);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::Button, true, on, &label)
                });
                let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
                if on {
                    p.rect_filled(r, 2.0, INK);
                } else if response.hovered() || response.has_focus() {
                    p.rect_filled(r, 2.0, LINE);
                }
                let ink = if on { PLATE } else { INK };
                let colour = if on { PLATE } else { o.kind.colour(true) };
                let y = r.center().y;
                o.kind.mark(&p, Pos2::new(r.left() + 12.0, y), 5.5, Stroke::new(2.0, colour));
                let font = egui::TextStyle::Body.resolve(ui.style());
                p.text(
                    Pos2::new(r.left() + 28.0, y),
                    Align2::LEFT_CENTER,
                    label,
                    font.clone(),
                    ink,
                );
                let note = self.verdict(i).map(String::from);
                let note = note.unwrap_or_else(|| format!("mag {}", self.number(o.row.mag, 1)));
                p.text(Pos2::new(r.right() - 6.0, y), Align2::RIGHT_CENTER, note, font, ink);
                if response.clicked() {
                    act.select = Some(i);
                }
            }
        });
    }

    fn search_form(&mut self, ui: &mut egui::Ui) {
        ui.heading(self.t("Busca", "Search"));
        let running = self.search.is_some();
        let names = [
            self.t("Velocidade em x, px/dia", "Velocity in x, px/day"),
            self.t("Velocidade em y, px/dia", "Velocity in y, px/day"),
        ];
        ui.add_enabled_ui(!running, |ui| {
            for (name, range) in names.into_iter().zip([&mut self.options.vx, &mut self.options.vy])
            {
                ui.label(name);
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut range.0).range(-9999.0..=range.1));
                    ui.add(egui::DragValue::new(&mut range.1).range(range.0..=9999.0));
                });
            }
        });
        let ready = !running && self.seq.is_some();
        let button = egui::Button::new(
            RichText::new(self.t("Começar a busca", "Start the search")).color(PLATE),
        );
        if ui.add_enabled(ready, button.fill(INK)).clicked() {
            self.start();
        }
        ui.separator();
    }

    /// Map of 24 degrees around the field: bright stars, ecliptic and the image.
    fn sky(&self, ui: &mut egui::Ui) {
        let side = ui.available_width().min(230.0);
        let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
        let p = ui.painter().with_clip_rect(rect);
        let (c, radius) = (rect.center(), side / 2.0);
        p.circle_filled(c, radius, PLATE);
        let Some(seq) = &self.seq else { return };
        let (ra0, dec0) = seq.centre();
        let scale = radius as f64 / 12f64.to_radians().sin();
        // Orthographic, north up and east to the left.
        let at = |ra: f64, dec: f64| {
            let (a, d, d0) = ((ra - ra0).to_radians(), dec.to_radians(), dec0.to_radians());
            let front = d0.sin() * d.sin() + d0.cos() * d.cos() * a.cos() > 0.0;
            let x = d.cos() * a.sin() * scale;
            let y = (d.sin() * d0.cos() - d.cos() * d0.sin() * a.cos()) * scale;
            (front && x.hypot(y) <= radius as f64).then(|| c - vec2(x as f32, y as f32))
        };
        let curve = |points: Vec<(f64, f64)>, stroke: Stroke| {
            for w in points.windows(2) {
                if let (Some(a), Some(b)) = (at(w[0].0, w[0].1), at(w[1].0, w[1].1)) {
                    p.line_segment([a, b], stroke);
                }
            }
        };
        let grid = Stroke::new(1.0, Color32::from_rgb(0xd3, 0xdc, 0xde));
        for d in (-80..90).step_by(10) {
            curve((0..=720).map(|r| (r as f64 / 2.0, d as f64)).collect(), grid);
        }
        for r in (0..360).step_by(15) {
            curve((-180..=180).map(|d| (r as f64, d as f64 / 2.0)).collect(), grid);
        }
        // Obliquity at J2000, IAU 1976.
        let tilt = 23.439_291f64.to_radians();
        let ecliptic = |l: i32| {
            let l = (l as f64 / 2.0).to_radians();
            let ra = (tilt.cos() * l.sin()).atan2(l.cos());
            (ra.to_degrees(), (tilt.sin() * l.sin()).asin().to_degrees())
        };
        // Gaps make it a dashed line.
        for k in 0..240 {
            curve((3 * k..3 * k + 3).map(ecliptic).collect(), Stroke::new(1.5, AMBER));
        }
        let mut near = (f64::MAX, "");
        for l in STARS.lines() {
            let f: Vec<&str> = l.split('\t').collect();
            let v = |i: usize| f[i].parse::<f64>().unwrap();
            let (ra, dec) = (v(0), v(1));
            if let Some(s) = at(ra, dec) {
                p.circle_filled(s, (4.4 - 0.8 * v(2)).clamp(1.0, 4.5) as f32, INK);
            }
            let d = separation((ra0, dec0), (ra, dec));
            if d < near.0 {
                near = (d, f[3]);
            }
        }
        let red = Stroke::new(2.0, Kind::Unknown.colour(true));
        let corners = seq.corners();
        curve((0..=4).map(|i| corners[i % 4]).collect(), red);
        let font = FontId::proportional(12.0);
        for (dir, text) in [
            (vec2(0.0, -1.0), "N"),
            (vec2(-1.0, 0.0), self.t("L", "E")),
            (vec2(1.0, 0.0), self.t("O", "W")),
        ] {
            p.text(c + dir * (radius - 9.0), Align2::CENTER_CENTER, text, font.clone(), FAINT);
        }
        let (star, frame) = (
            self.t("Estrela brilhante mais próxima", "Nearest bright star"),
            self.t(
                "Quadrado: a imagem. Tracejado: a eclíptica.",
                "Square: the image. Dashed: the ecliptic.",
            ),
        );
        let text = format!("{star}: {}, {}°. {frame}", near.1, self.number(near.0, 1));
        ui.label(RichText::new(text).small().color(FAINT));
    }

    fn plate(&mut self, ui: &mut egui::Ui, act: &mut Action) {
        let Some(seq) = self.seq.clone() else {
            if self.failed.is_none() {
                ui.centered_and_justified(|ui| ui.spinner());
            }
            return;
        };
        let (iw, ih) = (self.image.0, self.image.1);
        let texture = self.plate.get_or_insert_with(|| {
            let image = picture([iw, ih], &self.image.2, (-1.6, 2.6), self.negative);
            ui.ctx().load_texture("plate", image, egui::TextureOptions::LINEAR)
        });
        let id = texture.id();
        let room = ui.available_size();
        let k = (room.x / seq.w as f32).min(room.y / seq.h as f32);
        let (rect, response) =
            ui.allocate_exact_size(vec2(seq.w as f32 * k, seq.h as f32 * k), Sense::click());
        let p = ui.painter().with_clip_rect(rect);
        let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        p.image(id, rect, whole, Color32::WHITE);
        let at = |x: f64, y: f64| rect.min + vec2(x as f32, y as f32) * k;

        if let Some(s) = &self.search {
            for (n, b) in s.blocks.iter().enumerate().skip(s.done) {
                let r =
                    Rect::from_min_max(at(b[0] as f64, b[1] as f64), at(b[2] as f64, b[3] as f64));
                if n == s.done {
                    let stroke = Stroke::new(3.0, AMBER);
                    p.rect_stroke(r, 0.0, stroke, egui::StrokeKind::Inside);
                } else {
                    let veil = if self.negative { TABLE } else { INK };
                    p.rect_filled(r, 0.0, veil.gamma_multiply(0.7));
                }
            }
        }
        for (i, o) in self.objects.iter().enumerate() {
            if !self.show[o.kind as usize] {
                continue;
            }
            let on = self.selected == Some(i);
            let colour = o.kind.colour(self.negative);
            let stroke = Stroke::new(if on { 3.0 } else { 1.7 }, colour);
            let (c, size) = (at(o.row.x, o.row.y), if on { 12.0 } else { 7.0 });
            o.kind.mark(&p, c, size, stroke);
            if o.kind == Kind::Rejected {
                continue;
            }
            let v = vec2(o.row.vx as f32, o.row.vy as f32);
            let edge = if o.kind == Kind::Known { v.x.abs().max(v.y.abs()) } else { v.length() };
            let from = c + v / edge.max(1.0) * size;
            // As long as the path during the sequence, but never too short to see.
            let path = (v.length() * k * seq.half_span() as f32 / 12.0).max(12.0);
            p.arrow(from, v.normalized() * path, stroke);
            if on {
                let anchor = if c.y - rect.top() < 40.0 { 24.0 } else { -24.0 };
                let font = FontId::proportional(14.0);
                let text = p.layout_no_wrap(self.label(i), font, colour);
                let mut r = Rect::from_center_size(c + vec2(0.0, anchor), text.size());
                r = r.translate(vec2(
                    (rect.left() + 6.0 - r.left()).max(0.0)
                        - (r.right() - rect.right() + 6.0).max(0.0),
                    0.0,
                ));
                let back = if self.negative { PLATE } else { INK };
                p.rect_filled(r.expand2(vec2(5.0, 1.0)), 2.0, back.gamma_multiply(0.92));
                p.galley(r.min, text, colour);
            }
        }
        let near = response.hover_pos().and_then(|m| {
            let d = |&i: &usize| at(self.objects[i].row.x, self.objects[i].row.y).distance(m);
            let list = self.listed();
            list.into_iter().filter(|i| d(i) < 16.0).min_by(|a, b| d(a).total_cmp(&d(b)))
        });
        if let Some(i) = near {
            if response.clicked() {
                act.select = Some(i);
            }
            let text =
                format!("{}, mag {}", self.label(i), self.number(self.objects[i].row.mag, 1));
            response.on_hover_text_at_pointer(text);
        }
    }

    fn status(&self, ui: &mut egui::Ui) {
        ui.add_space(3.0);
        ui.horizontal_wrapped(|ui| {
            if let Some(e) = &self.failed {
                let text = format!("{}: {e}", self.t("Parou com um erro", "Stopped by an error"));
                ui.label(RichText::new(text).color(Kind::Unknown.colour(true)));
            } else if let Some(s) = &self.search {
                ui.spinner();
                let minutes = s.start.elapsed().as_secs() / 60;
                ui.label(format!(
                    "{} {} {} {}, {minutes} min",
                    self.t("Procurando na região", "Searching region"),
                    s.done + 1,
                    self.t("de", "of"),
                    s.blocks.len()
                ));
            } else if let (Some(n), Some(seq)) = (self.cutting, &self.seq) {
                ui.add(
                    egui::ProgressBar::new(n as f32 / seq.len() as f32)
                        .desired_width(160.0)
                        .fill(INK),
                );
                ui.label(self.t("Preparando os recortes", "Preparing the cutouts"));
            } else if self.known.is_none() && self.seq.is_some() {
                ui.spinner();
                ui.label(self.t("Consultando o catálogo", "Checking the catalogue"));
            } else if self.seq.is_some() {
                ui.label(
                    RichText::new(self.t(
                        "Clique em uma marca para abrir a ficha. Setas trocam de candidato, espaço toca a soma. Áreas lisas não têm dados.",
                        "Click a mark to open it. Arrows change candidate, space plays the sum. Smooth areas have no data.",
                    ))
                    .color(FAINT),
                );
            }
        });
        ui.add_space(3.0);
    }

    fn details(&mut self, ui: &mut egui::Ui, act: &mut Action) {
        ui.add_space(4.0);
        let (Some(i), Some(seq)) = (self.selected, self.seq.clone()) else {
            ui.label(self.t(
                "Os candidatos aparecem aqui quando a busca encontrar algum.",
                "Candidates show up here when the search finds some.",
            ));
            return;
        };
        let o = &self.objects[i];
        let title = RichText::new(self.label(i)).size(22.0).strong();
        ui.label(title.color(o.kind.colour(true)));
        let about = match (&self.known, o.kind) {
            (_, Kind::Known) => self
                .t(
                    "Asteroide conhecido, encontrado onde a órbita previa.",
                    "Known asteroid, found where its orbit predicted.",
                )
                .into(),
            (None, _) => self.t("Ainda não comparado com o catálogo.", "Not compared yet.").into(),
            (Some(Err(e)), _) => {
                format!("{}: {e}", self.t("Catálogo indisponível", "Catalogue not available"))
            }
            _ if !o.maybe.is_empty() => format!(
                "{} {}, {}",
                self.t("Pode ser", "Could be"),
                o.maybe,
                self.t("de órbita imprecisa.", "with a poor orbit.")
            ),
            _ => self
                .t(
                    "Não bate com nenhum asteroide de órbita bem conhecida. Pode ser um objeto real ou um falso positivo.",
                    "Matches no asteroid with a good orbit. It may be a real object or a false positive.",
                )
                .into(),
        };
        ui.label(RichText::new(about).color(FAINT));
        ui.add_space(6.0);

        let n = seq.len();
        if let Some(start) = self.playing {
            let u = start.elapsed().as_secs_f64() / PLAY;
            self.step = ((u * n as f64) as usize).clamp(1, n);
            if u >= 1.0 {
                self.playing = None;
            }
            ui.ctx().request_repaint();
        }
        if self.made_for != Some((i, self.step, self.negative)) {
            self.cutouts.clear();
            if let Some(s) = &self.objects[i].stamps {
                let third = |g: usize| s.sum(g * n / 3..(g + 1) * n / 3);
                let single = (s.single(self.step - 1).to_vec(), (-3.0, 7.0));
                let sums = [s.sum(0..self.step), third(0), third(1), third(2)];
                let all = [single].into_iter().chain(sums.map(|v| (v, (-3.0, 9.0))));
                for (k, (v, range)) in all.enumerate() {
                    let image = picture([SIDE, SIDE], &v, range, self.negative);
                    let options = egui::TextureOptions::NEAREST;
                    self.cutouts.push(ui.ctx().load_texture(format!("cutout{k}"), image, options));
                }
            }
            self.made_for = Some((i, self.step, self.negative));
        }
        let one =
            format!("{} {} {} {n}", self.t("Pose", "Exposure"), self.step, self.t("de", "of"));
        let sum = format!("{} {}", self.step, self.t("poses somadas", "exposures added"));
        self.row(ui, 0, &[one, sum]);
        ui.horizontal(|ui| {
            let name = if self.playing.is_some() {
                self.t("Parar", "Stop")
            } else {
                self.t("Tocar", "Play")
            };
            let button = egui::Button::new(RichText::new(name).color(PLATE)).fill(INK);
            if ui.add(button).clicked() {
                self.playing = if self.playing.is_some() { None } else { Some(Instant::now()) };
            }
            ui.spacing_mut().slider_width = ui.available_width() - 12.0;
            let slider = egui::Slider::new(&mut self.step, 1..=n).show_value(false);
            if ui.add(slider).changed() {
                self.playing = None;
            }
        });
        ui.add_space(6.0);
        ui.heading(
            self.t("Três grupos de poses diferentes", "Three groups of different exposures"),
        );
        let parts = self.objects[i].row.parts;
        let names = [self.t("Início", "Start"), self.t("Meio", "Middle"), self.t("Fim", "End")];
        let captions: Vec<String> = names
            .iter()
            .zip(parts)
            .map(|(name, lh)| format!("{name}, LH {}", self.number(lh, 1)))
            .collect();
        self.row(ui, 2, &captions);
        ui.add_space(6.0);

        let r = &self.objects[i].row;
        let speed = self.number(r.track.rate.0.hypot(r.track.rate.1), 1);
        for (name, value) in [
            ("Magnitude", self.number(r.mag, 2)),
            (self.t("Significância (LH)", "Significance (LH)"), self.number(r.lh, 1)),
            (
                self.t("Movimento", "Motion"),
                format!("{speed}\" {}", self.t("por hora", "per hour")),
            ),
            (self.t("Posição", "Position"), position(r.track.ra, r.track.dec)),
        ] {
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).color(FAINT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(value);
                });
            });
        }
        ui.add_space(6.0);
        ui.heading(self.t("O que você vê?", "What do you see?"));
        let now = self.verdicts.get(&key(r)).cloned();
        ui.columns(3, |c| {
            for (ui, (value, name)) in c.iter_mut().zip([
                ("real", self.t("Real", "Real")),
                ("false", self.t("Falso", "False")),
                ("unsure", self.t("Dúvida", "Unsure")),
            ]) {
                let on = now.as_deref() == Some(value);
                let text = RichText::new(name).color(if on { PLATE } else { INK });
                let button = egui::Button::new(text).fill(if on { INK } else { PLATE });
                let size = vec2(ui.available_width(), 36.0);
                if ui
                    .add_sized(size, button.selected(on).fill(if on { INK } else { PLATE }))
                    .clicked()
                {
                    act.verdict = Some(value);
                }
            }
        });
    }

    /// A row of cutouts, starting at `first`, with a caption under each.
    fn row(&self, ui: &mut egui::Ui, first: usize, captions: &[String]) {
        ui.columns(captions.len(), |c| {
            for (k, (ui, caption)) in c.iter_mut().zip(captions).enumerate() {
                let side = ui.available_width();
                let (r, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
                match self.cutouts.get(first + k) {
                    Some(t) => {
                        let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                        ui.painter().image(t.id(), r, whole, Color32::WHITE);
                    }
                    None => _ = ui.painter().rect_filled(r, 2.0, PLATE),
                }
                ui.label(RichText::new(caption).small().color(FAINT));
            }
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.receive();
        self.keys(ui.ctx());
        if self.search.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        }
        let mut act = Action::default();
        egui::Panel::top("header").show(ui, |ui| self.header(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status(ui));
        let side = egui::Panel::left("list").resizable(false).exact_size(262.0);
        side.show(ui, |ui| self.sidebar(ui, &mut act));
        let side = egui::Panel::right("details").resizable(false).exact_size(360.0);
        side.show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.details(ui, &mut act));
        });
        egui::CentralPanel::default().show(ui, |ui| self.plate(ui, &mut act));
        if let Some(i) = act.select {
            self.select(i);
        }
        if let Some(v) = act.verdict {
            self.judge(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_is_sexagesimal() {
        assert_eq!(position(281.62, -25.1375), "18h46m28s, −25°08'15\"");
        assert_eq!(position(0.0, 0.5), "00h00m00s, +00°30'00\"");
    }

    #[test]
    fn star_table_is_complete() {
        for l in STARS.lines() {
            let f: Vec<&str> = l.split('\t').collect();
            assert_eq!(f.len(), 4, "{l}");
            assert!(f[..3].iter().all(|v| v.parse::<f64>().is_ok()), "{l}");
        }
        assert_eq!(STARS.lines().count(), 513);
    }
}
