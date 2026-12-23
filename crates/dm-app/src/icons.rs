//! Original artwork, drawn as distance-field shapes on a 32-unit grid at any pixel size.
use crate::win32::gdi::{icon_from_bgra, Icon};
use crate::win32::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Art {
    /// The program's own icon, in its own colours. All others are drawn in one colour.
    App,
    /// Beside a word that opens a menu.
    Down,
    Resume,
    Pause,
    PauseAll,
    Delete,
    Clear,
    Sort,
    Menu,
    Search,
    All,
    Active,
    Finished,
    Compressed,
    Documents,
    Music,
    Programs,
    Video,
    Other,
    Queue,
    Connection,
    SaveTo,
    Proxy,
    Key,
    Speed,
    Alert,
}

type Rgb = (u8, u8, u8);
struct Canvas {
    n: usize,
    /// Premultiplied r, g, b, a.
    px: Vec<[f32; 4]>,
}
type P = (f32, f32);

fn circle(c: P, r: f32) -> impl Fn(P) -> f32 {
    move |p| (p.0 - c.0).hypot(p.1 - c.1) - r
}
fn rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> impl Fn(P) -> f32 {
    move |p| {
        let dx = (p.0 - x - w / 2.0).abs() - w / 2.0 + r;
        let dy = (p.1 - y - h / 2.0).abs() - h / 2.0 + r;
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
    }
}
fn line(a: P, b: P, half: f32) -> impl Fn(P) -> f32 {
    move |p| {
        let (bx, by) = (b.0 - a.0, b.1 - a.1);
        let (px, py) = (p.0 - a.0, p.1 - a.1);
        let t = ((px * bx + py * by) / (bx * bx + by * by)).clamp(0.0, 1.0);
        (px - bx * t).hypot(py - by * t) - half
    }
}
fn poly(v: Vec<P>) -> impl Fn(P) -> f32 {
    move |p| {
        let mut d = f32::MAX;
        let mut inside = false;
        for i in 0..v.len() {
            let (a, b) = (v[i], v[(i + 1) % v.len()]);
            d = d.min(line(a, b, 0.0)(p));
            if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
                inside = !inside;
            }
        }
        if inside {
            -d
        } else {
            d
        }
    }
}

impl Canvas {
    fn new(n: usize) -> Self {
        Canvas {
            n,
            px: vec![[0.0; 4]; n * n],
        }
    }
    /// Fills a shape with a top-to-bottom gradient.
    fn fill(&mut self, s: &dyn Fn(P) -> f32, top: Rgb, bot: Rgb) {
        let k = 32.0 / self.n as f32;
        for y in 0..self.n {
            for x in 0..self.n {
                let p = ((x as f32 + 0.5) * k, (y as f32 + 0.5) * k);
                let a = (0.5 - s(p) / k).clamp(0.0, 1.0);
                if a <= 0.0 {
                    continue;
                }
                let t = p.1 / 32.0;
                let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) / 255.0;
                let c = [mix(top.0, bot.0), mix(top.1, bot.1), mix(top.2, bot.2), 1.0];
                let q = &mut self.px[y * self.n + x];
                for i in 0..4 {
                    q[i] = c[i] * a + q[i] * (1.0 - a);
                }
            }
        }
    }
    /// Outlined shape. The outline is never thinner than a pixel.
    fn solid(&mut self, s: impl Fn(P) -> f32, edge: Rgb, top: Rgb, bot: Rgb) {
        let w = (32.0 / self.n as f32).max(1.1);
        self.fill(&s, edge, edge);
        self.fill(&|p| s(p) + w, top, bot);
    }
    fn flat(&mut self, s: impl Fn(P) -> f32, c: Rgb) {
        self.fill(&s, c, c);
    }
    fn bgra(&self) -> Vec<u32> {
        self.px
            .iter()
            .map(|q| {
                let a = q[3];
                if a <= 0.0 {
                    return 0;
                }
                let b = |v: f32| (v * 255.0 + 0.5) as u32;
                b(a) << 24 | b(q[0] / a) << 16 | b(q[1] / a) << 8 | b(q[2] / a)
            })
            .collect()
    }
    /// A line through all points.
    fn path(&mut self, v: &[P], c: Rgb) {
        let w = self.pen();
        for p in v.windows(2) {
            self.flat(line(p[0], p[1], w), c);
        }
    }
    fn hollow(&mut self, s: impl Fn(P) -> f32, c: Rgb) {
        let w = self.pen();
        self.flat(move |p| s(p).abs() - w, c);
    }
    /// Half the width of a line: never thinner than a good pixel.
    fn pen(&self) -> f32 {
        (32.0 / self.n as f32 * 0.65).max(1.35)
    }
}

const WHITE: Rgb = (255, 255, 255);

fn draw(art: Art, n: usize, ink: Rgb) -> Canvas {
    let mut k = Canvas::new(n);
    let c = &mut k;
    match art {
        Art::App => {
            // A tide pool: arrow sinking into two waves.
            let tile = rect(1.0, 1.0, 30.0, 30.0, 7.0);
            c.solid(&tile, (10, 70, 92), (92, 222, 214), (14, 124, 160));
            let wave = |lvl: f32, ph: f32| {
                let tile = rect(2.2, 2.2, 27.6, 27.6, 6.0);
                move |p: P| tile(p).max(lvl + (p.0 * 0.45 + ph).sin() * 1.6 - p.1)
            };
            c.flat(wave(20.5, 0.0), (176, 240, 240));
            let arrow = poly(vec![
                (13.0, 4.5),
                (19.0, 4.5),
                (19.0, 13.0),
                (24.5, 13.0),
                (16.0, 23.0),
                (7.5, 13.0),
                (13.0, 13.0),
            ]);
            c.flat(arrow, WHITE);
            c.flat(wave(24.5, 2.4), (8, 88, 124));
        }
        Art::Down => c.path(&[(7.0, 12.0), (16.0, 21.0), (25.0, 12.0)], ink),
        Art::Resume => c.flat(poly(vec![(9.0, 5.0), (27.0, 16.0), (9.0, 27.0)]), ink),
        Art::Pause => {
            c.flat(rect(8.0, 6.0, 5.5, 20.0, 1.5), ink);
            c.flat(rect(18.5, 6.0, 5.5, 20.0, 1.5), ink);
        }
        Art::PauseAll => {
            c.hollow(circle((16.0, 16.0), 12.0), ink);
            c.flat(rect(11.0, 10.5, 3.6, 11.0, 1.0), ink);
            c.flat(rect(17.4, 10.5, 3.6, 11.0, 1.0), ink);
        }
        Art::Delete => {
            c.path(&[(5.0, 8.5), (27.0, 8.5)], ink);
            c.path(&[(12.0, 8.0), (12.0, 4.5), (20.0, 4.5), (20.0, 8.0)], ink);
            c.path(&[(7.5, 9.0), (9.0, 27.5), (23.0, 27.5), (24.5, 9.0)], ink);
            c.path(&[(13.5, 14.0), (13.5, 22.5)], ink);
            c.path(&[(18.5, 14.0), (18.5, 22.5)], ink);
        }
        Art::Clear => {
            for (y, x) in [(8.0, 27.0), (16.0, 14.0), (24.0, 12.0)] {
                c.path(&[(5.0, y), (x, y)], ink);
            }
            c.path(&[(17.0, 20.5), (21.0, 25.0), (28.0, 15.5)], ink);
        }
        Art::Sort => {
            c.path(&[(10.0, 5.0), (10.0, 27.0)], ink);
            c.path(&[(4.5, 21.5), (10.0, 27.0), (15.5, 21.5)], ink);
            c.path(&[(22.0, 27.0), (22.0, 5.0)], ink);
            c.path(&[(16.5, 10.5), (22.0, 5.0), (27.5, 10.5)], ink);
        }
        Art::Menu => {
            for y in [8.0, 16.0, 24.0] {
                c.path(&[(5.0, y), (27.0, y)], ink);
            }
        }
        Art::Search => {
            c.hollow(circle((14.0, 14.0), 8.5), ink);
            c.path(&[(20.5, 20.5), (27.5, 27.5)], ink);
        }
        Art::All => {
            c.path(&[(16.0, 4.0), (16.0, 19.0)], ink);
            c.path(&[(9.5, 13.0), (16.0, 19.5), (22.5, 13.0)], ink);
            c.path(&[(4.5, 20.0), (4.5, 27.5), (27.5, 27.5), (27.5, 20.0)], ink);
        }
        Art::Active => {
            c.hollow(circle((16.0, 16.0), 12.0), ink);
            c.path(&[(16.0, 9.5), (16.0, 21.5)], ink);
            c.path(&[(11.0, 17.0), (16.0, 22.0), (21.0, 17.0)], ink);
        }
        Art::Finished => {
            c.hollow(circle((16.0, 16.0), 12.0), ink);
            c.path(&[(10.5, 16.5), (14.5, 20.5), (21.5, 12.0)], ink);
        }
        Art::Compressed => {
            c.hollow(rect(4.0, 5.0, 24.0, 7.0, 1.5), ink);
            c.path(&[(6.0, 12.0), (6.0, 27.5), (26.0, 27.5), (26.0, 12.0)], ink);
            c.path(&[(13.0, 18.0), (19.0, 18.0)], ink);
        }
        Art::Documents => {
            page(c, ink);
            c.path(&[(11.5, 17.0), (20.5, 17.0)], ink);
            c.path(&[(11.5, 22.5), (20.5, 22.5)], ink);
        }
        Art::Other => page(c, ink),
        Art::Music => {
            c.hollow(circle((9.5, 23.5), 4.0), ink);
            c.hollow(circle((23.0, 21.0), 4.0), ink);
            c.path(&[(13.5, 23.5), (13.5, 7.5), (27.0, 5.0), (27.0, 21.0)], ink);
        }
        Art::Programs => {
            c.hollow(rect(3.5, 5.5, 25.0, 21.0, 2.5), ink);
            c.path(&[(4.0, 12.0), (28.0, 12.0)], ink);
        }
        Art::Video => {
            c.hollow(rect(3.5, 6.0, 25.0, 20.0, 3.0), ink);
            c.flat(poly(vec![(13.0, 11.0), (21.0, 16.0), (13.0, 21.0)]), ink);
        }
        Art::Queue => {
            for y in [8.0, 16.0, 24.0] {
                c.flat(circle((6.5, y), 2.1), ink);
                c.path(&[(12.5, y), (27.0, y)], ink);
            }
        }
        Art::Connection => {
            for (y, x) in [(8.0, 23.0), (16.0, 14.0), (24.0, 19.0)] {
                c.path(&[(4.5, y), (27.5, y)], ink);
                c.flat(circle((x, y), 3.6), ink);
            }
        }
        Art::SaveTo => {
            let v = [
                (3.5, 26.5),
                (3.5, 6.0),
                (12.5, 6.0),
                (15.5, 10.0),
                (28.5, 10.0),
                (28.5, 26.5),
                (3.5, 26.5),
            ];
            c.path(&v, ink);
        }
        Art::Proxy => {
            c.hollow(circle((16.0, 16.0), 12.0), ink);
            c.path(&[(4.0, 16.0), (28.0, 16.0)], ink);
            c.hollow(
                |p: P| ((p.0 - 16.0) * 2.1).hypot(p.1 - 16.0) / 1.5 - 8.0,
                ink,
            );
        }
        Art::Key => {
            c.hollow(circle((10.5, 21.5), 6.0), ink);
            c.path(&[(15.0, 17.0), (27.5, 4.5)], ink);
            c.path(&[(21.5, 10.5), (26.0, 15.0)], ink);
        }
        Art::Speed => {
            c.hollow(circle((16.0, 16.0), 12.0), ink);
            c.path(&[(16.0, 16.0), (21.5, 10.0)], ink);
            c.flat(circle((16.0, 16.0), 2.4), ink);
        }
        Art::Alert => {
            c.path(&[(16.0, 4.5), (28.5, 27.0), (3.5, 27.0), (16.0, 4.5)], ink);
            c.path(&[(16.0, 12.5), (16.0, 19.0)], ink);
            c.flat(circle((16.0, 23.0), 1.7), ink);
        }
    }
    k
}
fn page(c: &mut Canvas, ink: Rgb) {
    let v = [
        (6.5, 4.0),
        (19.0, 4.0),
        (25.5, 10.5),
        (25.5, 28.0),
        (6.5, 28.0),
        (6.5, 4.0),
    ];
    c.path(&v, ink);
    c.path(&[(18.5, 4.5), (18.5, 11.0), (25.0, 11.0)], ink);
}

/// In the accent colour, or for `App` in its own.
pub fn icon(art: Art, px: i32) -> Icon {
    tinted(art, px, theme::pal().accent)
}
pub fn tinted(art: Art, px: i32, c: u32) -> Icon {
    let ink = (c as u8, (c >> 8) as u8, (c >> 16) as u8);
    icon_from_bgra(&draw(art, px as usize, ink).bgra(), px)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Files in `assets/`, made from the same art as the program's own icon.
    mod assets {
        use super::super::*;

        fn crc(parts: &[&[u8]]) -> u32 {
            let mut c = !0u32;
            for b in parts.iter().flat_map(|p| p.iter()) {
                c ^= *b as u32;
                for _ in 0..8 {
                    c = c >> 1 ^ if c & 1 == 1 { 0xEDB8_8320 } else { 0 };
                }
            }
            !c
        }
        fn png(n: usize) -> Vec<u8> {
            let mut raw = Vec::new();
            for row in draw(Art::App, n, WHITE).bgra().chunks(n) {
                raw.push(0); // no filter
                for p in row {
                    raw.extend([(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]);
                }
            }
            // zlib with stored blocks
            let mut z = vec![0x78, 0x01];
            let blocks = raw.chunks(65535).count();
            for (i, b) in raw.chunks(65535).enumerate() {
                z.push((i + 1 == blocks) as u8);
                z.extend((b.len() as u16).to_le_bytes());
                z.extend((!(b.len() as u16)).to_le_bytes());
                z.extend(b);
            }
            let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), v| {
                let a = (a + *v as u32) % 65521;
                (a, (b + a) % 65521)
            });
            z.extend((b << 16 | a).to_be_bytes());

            let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
            let mut chunk = |kind: &[u8], data: &[u8]| {
                out.extend((data.len() as u32).to_be_bytes());
                out.extend(kind);
                out.extend(data);
                out.extend(crc(&[kind, data]).to_be_bytes());
            };
            let mut head = Vec::new();
            head.extend((n as u32).to_be_bytes());
            head.extend((n as u32).to_be_bytes());
            head.extend([8, 6, 0, 0, 0]);
            chunk(b"IHDR", &head);
            chunk(b"IDAT", &z);
            chunk(b"IEND", &[]);
            out
        }
        /// A 32-bit bitmap as icon files hold it: bottom row first, then an unused mask.
        fn dib(n: usize) -> Vec<u8> {
            let mut o = Vec::new();
            o.extend(40u32.to_le_bytes());
            o.extend((n as u32).to_le_bytes());
            o.extend((n as u32 * 2).to_le_bytes());
            o.extend(1u16.to_le_bytes());
            o.extend(32u16.to_le_bytes());
            o.extend([0; 24]);
            for row in draw(Art::App, n, WHITE).bgra().chunks(n).rev() {
                o.extend(row.iter().flat_map(|p| p.to_le_bytes()));
            }
            o.extend(vec![0; n.div_ceil(32) * 4 * n]);
            o
        }
        fn ico() -> Vec<u8> {
            let sizes = [16usize, 20, 24, 32, 40, 48, 64, 128, 256];
            let mut head = vec![0, 0, 1, 0, sizes.len() as u8, 0];
            let mut body = Vec::new();
            for n in sizes {
                let img = if n == 256 { png(n) } else { dib(n) };
                head.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]); // 256 is written as 0
                head.extend((img.len() as u32).to_le_bytes());
                head.extend(((6 + 16 * sizes.len() + body.len()) as u32).to_le_bytes());
                body.extend(img);
            }
            head.extend(body);
            head
        }
        fn files() -> Vec<(std::path::PathBuf, Vec<u8>)> {
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
            let mut v = vec![(dir.join("tidepull.ico"), ico())];
            v.extend([16, 32, 48, 128].map(|n| (dir.join(format!("icon-{n}.png")), png(n))));
            v
        }
        /// After changing the art: `cargo test -p dm-app write_assets -- --ignored`
        #[test]
        #[ignore = "writes to assets/"]
        fn write_assets() {
            for (p, b) in files() {
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, b).unwrap();
            }
        }
        #[test]
        fn assets_match_the_art() {
            assert_eq!(crc(&[b"123456789"]), 0xCBF4_3926);
            for (p, b) in files() {
                assert!(
                    std::fs::read(&p).unwrap() == b,
                    "{} is out of date",
                    p.display()
                );
            }
        }
    }
    #[test]
    fn every_icon_draws_and_leaves_a_transparent_corner() {
        use Art::*;
        for a in [
            App, Down, Resume, Pause, PauseAll, Delete, Clear, Sort, Menu, Search, All, Active,
            Finished, Compressed, Documents, Music, Programs, Video, Other, Queue, Connection,
            SaveTo, Proxy, Key, Speed, Alert,
        ] {
            for n in [16, 32, 48] {
                let b = draw(a, n, WHITE).bgra();
                assert_eq!(b[0] >> 24, 0, "{a:?} corner at {n}");
                assert!(
                    b.iter().filter(|p| *p >> 24 > 127).count() > n * n / 20,
                    "{a:?}"
                );
            }
        }
    }
}
