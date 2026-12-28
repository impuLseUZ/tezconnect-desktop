//! Screen pixels to the encoder's picture format on the CPU: BGRX to I420 with BT.709
//! studio range, the same as the Windows and macOS hosts send.

/// A 4:2:0 picture: the Y plane, then U and V at half the width and height.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct I420 {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl I420 {
    /// A black picture; both sides must be even.
    pub fn new(width: usize, height: usize) -> Self {
        debug_assert!(width.is_multiple_of(2) && height.is_multiple_of(2));
        let luma = width * height;
        let mut data = vec![16; luma];
        data.resize(luma * 3 / 2, 128);
        Self { width, height, data }
    }

    /// The Y, U and V planes.
    pub fn planes(&self) -> (&[u8], &[u8], &[u8]) {
        let luma = self.width * self.height;
        let (y, chroma) = self.data.split_at(luma);
        let (u, v) = chroma.split_at(luma / 4);
        (y, u, v)
    }

    /// Fills the picture from `source`, scaled to this picture's size if it differs.
    pub fn fill(&mut self, source: &Pixels<'_>) {
        let (width, height) = (self.width, self.height);
        let luma = width * height;
        let (y, chroma) = self.data.split_at_mut(luma);
        let (u, v) = chroma.split_at_mut(luma / 4);
        // Whole pairs of lines per band; a second thread pays off only for big pictures.
        let threads = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, MAX_THREADS));
        let threads = if luma >= THREADS_FROM { threads } else { 1 };
        let pairs = (height / 2).div_ceil(threads);
        let bands = y
            .chunks_mut(pairs * 2 * width)
            .zip(u.chunks_mut(pairs * width / 2).zip(v.chunks_mut(pairs * width / 2)))
            .enumerate();
        std::thread::scope(|scope| {
            for (index, (y, (u, v))) in bands {
                let mut band = move || {
                    let convert = if source.red_first { band::<2, 0> } else { band::<0, 2> };
                    convert(source, (width, height), index * pairs * 2, y, u, v);
                };
                if threads == 1 {
                    band();
                } else {
                    scope.spawn(band);
                }
            }
        });
    }
}

const MAX_THREADS: usize = 4;
const THREADS_FROM: usize = 1280 * 720;

/// Pixels as X11 and PipeWire give them: four bytes, the last one unused.
pub struct Pixels<'a> {
    pub data: &'a [u8],
    pub stride: usize,
    pub width: usize,
    pub height: usize,
    /// R, G, B instead of B, G, R.
    pub red_first: bool,
}

/// Converts the lines from `first` on that fit in `y`, `u` and `v`; `BLUE` and `RED` are
/// where in a pixel these are.
fn band<const BLUE: usize, const RED: usize>(
    source: &Pixels<'_>,
    size: (usize, usize),
    first: usize,
    y: &mut [u8],
    u: &mut [u8],
    v: &mut [u8],
) {
    let (width, height) = size;
    let mut scaler = (source.width != width || source.height != height).then(|| Scaler::new(source, size));
    let half = width / 2;
    let lines = y.chunks_exact_mut(width * 2).zip(u.chunks_exact_mut(half).zip(v.chunks_exact_mut(half)));
    for (pair, (y, (u, v))) in lines.enumerate() {
        let row = first + pair * 2;
        let (upper, lower) = match scaler.as_mut() {
            Some(s) => s.lines(row),
            None => {
                let line = |n: usize| &source.data[n * source.stride..][..width * 4];
                (line(row), line(row + 1))
            }
        };
        let (y0, y1) = y.split_at_mut(width);
        luma::<BLUE, RED>(upper, y0);
        luma::<BLUE, RED>(lower, y1);
        for (((a, b), u), v) in upper.as_chunks::<8>().0.iter().zip(lower.as_chunks::<8>().0).zip(u).zip(v) {
            let sum = |c: usize| i32::from(a[c]) + i32::from(a[c + 4]) + i32::from(b[c]) + i32::from(b[c + 4]);
            let (blue, green, red) = (sum(BLUE), sum(1), sum(RED));
            // The sums are of four pixels: two bits more to shift away.
            *u = (((-6596 * red - 22189 * green + 28785 * blue + (1 << 17)) >> 18) + 128) as u8;
            *v = (((28784 * red - 26145 * green - 2639 * blue + (1 << 17)) >> 18) + 128) as u8;
        }
    }
}

fn luma<const BLUE: usize, const RED: usize>(line: &[u8], out: &mut [u8]) {
    for (p, y) in line.as_chunks::<4>().0.iter().zip(out) {
        let (blue, green, red) = (u32::from(p[BLUE]), u32::from(p[1]), u32::from(p[RED]));
        *y = (((11966 * red + 40254 * green + 4064 * blue + (1 << 15)) >> 16) + 16) as u8;
    }
}

/// Bilinear scaling, two lines at a time.
struct Scaler<'a> {
    source: &'a Pixels<'a>,
    height: usize,
    /// Left source pixel and the weight (of 256) of the one right of it.
    columns: Vec<(usize, u32)>,
    upper: Vec<u8>,
    lower: Vec<u8>,
}

/// Position `at` of `to` along `from` source pixels: the first one and the next's weight.
fn position(at: usize, from: usize, to: usize) -> (usize, u32) {
    let along = ((2 * at + 1) * from * 128 / to).saturating_sub(128);
    let first = (along / 256).min(from.saturating_sub(1));
    let weight = if first + 1 < from { (along % 256) as u32 } else { 0 };
    (first, weight)
}

impl<'a> Scaler<'a> {
    fn new(source: &'a Pixels<'a>, (width, height): (usize, usize)) -> Self {
        Self {
            source,
            height,
            columns: (0..width).map(|x| position(x, source.width, width)).collect(),
            upper: vec![0; width * 4],
            lower: vec![0; width * 4],
        }
    }

    fn lines(&mut self, row: usize) -> (&[u8], &[u8]) {
        for (n, out) in [(row, &mut self.upper), (row + 1, &mut self.lower)] {
            let (first, down) = position(n, self.source.height, self.height);
            let line = |n: usize| &self.source.data[n * self.source.stride..][..self.source.width * 4];
            let (above, below) = (line(first), line(first + usize::from(down > 0)));
            for (&(x, right), out) in self.columns.iter().zip(out.as_chunks_mut::<4>().0) {
                let next = x + usize::from(right > 0);
                for c in 0..3 {
                    let mix = |l: &[u8]| u32::from(l[x * 4 + c]) * (256 - right) + u32::from(l[next * 4 + c]) * right;
                    out[c] = ((mix(above) * (256 - down) + mix(below) * down + (1 << 15)) >> 16) as u8;
                }
            }
        }
        (&self.upper, &self.lower)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(width: usize, height: usize, bgr: [u8; 3]) -> Vec<u8> {
        [bgr[0], bgr[1], bgr[2], 0].repeat(width * height)
    }

    fn convert(data: &[u8], from: (usize, usize), to: (usize, usize)) -> I420 {
        let mut picture = I420::new(to.0, to.1);
        picture.fill(&Pixels { data, stride: from.0 * 4, width: from.0, height: from.1, red_first: false });
        picture
    }

    #[test]
    fn colours_are_bt709_studio_range() {
        for (bgr, yuv) in [
            ([0, 0, 0], [16, 128, 128]),
            ([255, 255, 255], [235, 128, 128]),
            ([0, 0, 255], [63, 102, 240]),
            ([0, 255, 0], [173, 42, 26]),
            ([255, 0, 0], [32, 240, 118]),
        ] {
            for to in [(8, 4), (4, 2)] {
                let picture = convert(&flat(8, 4, bgr), (8, 4), to);
                let (y, u, v) = picture.planes();
                for (plane, want) in [(y, yuv[0]), (u, yuv[1]), (v, yuv[2])] {
                    assert!(plane.iter().all(|&p| p.abs_diff(want) <= 1), "{bgr:?}: {plane:?}, not {want}");
                }
            }
        }
    }

    #[test]
    fn red_may_come_first() {
        let usual = convert(&flat(8, 4, [10, 90, 200]), (8, 4), (8, 4));
        let mut other = I420::new(8, 4);
        let data = flat(8, 4, [200, 90, 10]);
        other.fill(&Pixels { data: &data, stride: 32, width: 8, height: 4, red_first: true });
        assert_eq!(usual, other);
    }

    #[test]
    fn bands_and_padded_lines_give_the_same_picture() {
        // Big enough for several threads; every line ends in padding that must not show.
        let (width, height, stride) = (1280, 722, 1280 * 4 + 64);
        let mut data = vec![255; stride * height];
        for row in 0..height {
            for x in 0..width {
                let p = row * stride + x * 4;
                data[p..p + 3].fill((row % 200) as u8);
            }
        }
        let mut picture = I420::new(width, height);
        picture.fill(&Pixels { data: &data, stride, width, height, red_first: false });
        let (y, u, _) = picture.planes();
        for row in 0..height {
            let grey = 16 + ((row % 200) * 219 + 127) / 255;
            assert!(y[row * width..][..width].iter().all(|&p| usize::from(p).abs_diff(grey) <= 1), "line {row}");
        }
        assert!(u.iter().all(|&p| p == 128));
    }

    #[test]
    fn scaling_keeps_edges_where_they_were() {
        // Left half black, right half white, 3:2.
        let (width, height) = (24, 12);
        let mut data = flat(width, height, [0, 0, 0]);
        for (n, p) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            if n % width >= width / 2 {
                p.fill(255);
            }
        }
        let picture = convert(&data, (width, height), (16, 8));
        let line = &picture.planes().0[16 * 3..][..16];
        assert!(line[..7].iter().all(|&p| p == 16) && line[9..].iter().all(|&p| p == 235), "{line:?}");
    }
}
