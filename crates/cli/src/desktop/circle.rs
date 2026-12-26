//! Короткий след свободного курсора после выделения. Время берём из событий
//! мыши, чтобы задержки цикла сообщений не влияли на скорость жеста.

use std::collections::VecDeque;
use std::f64::consts::PI;

const SELECTION_MS: u32 = 6_000;
const LOOP_MS: u32 = 2_000;
const PAUSE_MS: u32 = 280;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Continue,
    Matched,
    Expired,
}

#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
    ms: u32,
}

impl Point {
    fn distance(self, other: Self) -> f64 {
        ((self.x - other.x).powi(2) + (self.y - other.y).powi(2)).sqrt()
    }
}

pub(super) struct CircleGesture {
    started: Option<u32>,
    scale: f64,
    points: VecDeque<Point>,
}

impl CircleGesture {
    pub(super) fn new(x: i32, y: i32, time: u32, scale: f32) -> Self {
        let mut gesture = Self {
            started: Some(time),
            scale: f64::from(scale.max(1.0)),
            points: VecDeque::new(),
        };
        gesture.sample(x, y, time);
        gesture
    }

    pub(super) fn sample(&mut self, x: i32, y: i32, time: u32) -> Outcome {
        if self
            .started
            .is_none_or(|start| time.wrapping_sub(start) > SELECTION_MS)
        {
            return Outcome::Expired;
        }
        let point = Point {
            x: f64::from(x) / self.scale,
            y: f64::from(y) / self.scale,
            ms: time,
        };
        if let Some(&last) = self.points.back() {
            if time.wrapping_sub(last.ms) > PAUSE_MS {
                self.points.clear();
            } else if last.distance(point) < 2.5 {
                return Outcome::Continue;
            }
        }
        while self
            .points
            .front()
            .is_some_and(|p| time.wrapping_sub(p.ms) > LOOP_MS)
            || self.points.len() >= 256
        {
            self.points.pop_front();
        }
        self.points.push_back(point);
        if self.closes_loop(point) {
            self.started = None;
            self.points.clear();
            return Outcome::Matched;
        }
        Outcome::Continue
    }

    // Проверяем хвосты следа: от выделенного слова до начала круга часто
    // есть прямой участок. Границы, площадь и длину обновляем за один проход.
    fn closes_loop(&self, end: Point) -> bool {
        let (mut left, mut right, mut top, mut bottom) = (end.x, end.x, end.y, end.y);
        let mut prev = end;
        let mut length = 0.0;
        let mut twice_area = 0.0;
        let mut longest_step = 0.0_f64;
        for (i, &p) in self.points.iter().enumerate().rev().skip(1) {
            left = left.min(p.x);
            right = right.max(p.x);
            top = top.min(p.y);
            bottom = bottom.max(p.y);
            let (w, h) = (right - left, bottom - top);
            let major = w.max(h);
            if major > 680.0 {
                break;
            }
            let step = prev.distance(p);
            length += step;
            longest_step = longest_step.max(step);
            twice_area += (p.x - end.x) * (prev.y - end.y) - (p.y - end.y) * (prev.x - end.x);
            prev = p;
            if self.points.len() - i < 9
                || end.ms.wrapping_sub(p.ms) < 75
                || major < 30.0
                || w.min(h) < (0.44 * major).max(22.0)
                || longest_step > 0.50 * major
            {
                continue;
            }
            // Зазор до начала в долях осей овала. Идеально замыкать круг не нужно.
            let gap = ((end.x - p.x) / w).powi(2) + ((end.y - p.y) / h).powi(2);
            if gap > 0.42_f64.powi(2) {
                continue;
            }
            // 4πA/P²: у круга единица, у обратного хода или восьмёрки почти ноль.
            let perimeter = length + p.distance(end);
            if 2.0 * PI * twice_area.abs() < 0.70 * perimeter * perimeter {
                continue;
            }
            // Для одного витка центр остаётся внутри, вдали от линии курсора.
            let (cx, cy) = ((left + right) * 0.5, (top + bottom) * 0.5);
            if self.points.range(i..).all(|q| {
                let r2 = ((q.x - cx) / w).powi(2) + ((q.y - cy) / h).powi(2);
                r2 >= 0.20_f64.powi(2)
            }) && !self.has_corners(i, major)
            {
                return true;
            }
        }
        false
    }

    // Углы измеряем на отрезках заметной длины, игнорируя дрожание кисти.
    // Один излом допустим, несколько резких поворотов характерны для многоугольника.
    fn has_corners(&self, first: usize, diameter: f64) -> bool {
        let span = 0.16 * diameter;
        let mut corner: Option<Point> = None;
        for i in first + 1..self.points.len() - 1 {
            let p = self.points[i];
            let Some(a) = self
                .points
                .range(first..i)
                .rev()
                .find(|q| q.distance(p) >= span)
            else {
                continue;
            };
            let Some(b) = self.points.range(i + 1..).find(|q| q.distance(p) >= span) else {
                continue;
            };
            let dot = (p.x - a.x) * (b.x - p.x) + (p.y - a.y) * (b.y - p.y);
            if dot < 0.30 * a.distance(p) * b.distance(p) {
                if let Some(prev) = corner {
                    if prev.distance(p) > span {
                        return true;
                    }
                } else {
                    corner = Some(p);
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    // Порядок и интервалы отсчётов приближены к движениям мыши, не к кадрам анимации.
    fn oval(rx: f64, ry: f64, turns: f64, steps: usize, phase: f64) -> Vec<(i32, i32)> {
        (0..=steps)
            .map(|i| {
                let t = phase + TAU * turns * i as f64 / steps as f64;
                ((rx * t.cos()).round() as i32, (ry * t.sin()).round() as i32)
            })
            .collect()
    }

    fn trace(points: &[(i32, i32)], step: u32, scale: f32) -> Vec<usize> {
        // Отрицательные координаты второго монитора и переполнение Win32 time.
        let start = u32::MAX - 103;
        let (x, y) = points[0];
        let mut gesture = CircleGesture::new(x - 1800, y - 120, start, scale);
        let mut hits = vec![];
        for (i, &(x, y)) in points.iter().enumerate().skip(1) {
            let time = start.wrapping_add(i as u32 * step);
            match gesture.sample(x - 1800, y - 120, time) {
                Outcome::Continue => {}
                Outcome::Matched => hits.push(i),
                Outcome::Expired => break,
            }
        }
        hits
    }

    #[test]
    fn rough_unclosed_loop_works_both_ways_even_after_a_lead_in() {
        let mut rough = vec![
            (31, 5),
            (28, 17),
            (19, 25),
            (12, 24),
            (4, 29),
            (-11, 25),
            (-21, 21),
            (-32, 13),
            (-36, 1),
            (-32, -11),
            (-30, -15),
            (-20, -23),
            (-8, -24),
            (1, -22),
            (13, -23),
            (22, -18),
            (28, -10),
        ];
        for _ in 0..2 {
            let mut path = vec![(184, -105), (130, -70), (60, -35)];
            path.extend_from_slice(&rough);
            let hits = trace(&path, 24, 1.0);
            assert_eq!(hits.len(), 1, "{path:?}");
            assert!(hits[0] >= 17, "слишком рано: {hits:?}");
            rough.reverse();
        }
    }

    #[test]
    fn a_single_turn_recognized_once_regardless_of_start_size_or_speed() {
        for phase in [0.0, 0.7, 2.2, 4.8] {
            for (rx, ry, steps, dt, scale) in [
                (18., 17., 18, 12, 1.0),
                (57., 33., 32, 18, 1.5),
                (49., 61., 12, 10, 2.0),
                (196., 231., 120, 14, 2.0),
                (81., 64., 155, 8, 1.0),
            ] {
                let path = oval(rx, ry, -1.0, steps, phase);
                let hits = trace(&path, dt, scale);
                assert_eq!(
                    hits.len(),
                    1,
                    "радиусы {rx}/{ry}, {steps} точек, фаза {phase}"
                );
                assert!(hits[0] >= steps * 4 / 5);
            }
        }
        assert_eq!(trace(&oval(48., 52., 2.5, 100, 0.3), 9, 1.0).len(), 1);
    }

    #[test]
    fn ignores_open_arcs_jitter_retracing_and_flat_ovals() {
        for phase in [0.0, 0.65, 1.8, 3.2] {
            for turns in [0.25, 0.5, 0.75] {
                assert!(trace(&oval(66., 62., turns, 40, phase), 17, 1.0).is_empty());
            }
        }
        for (rx, ry, scale) in [(7., 8., 1.), (15., 15., 2.), (100., 12., 1.)] {
            assert!(trace(&oval(rx, ry, 1.3, 52, 0.0), 16, scale).is_empty());
        }
        let mut back = oval(60., 55., 0.57, 28, 0.0);
        back.extend(back.clone().into_iter().rev());
        assert!(trace(&back, 12, 1.0).is_empty());
        let zigzag: Vec<_> = (0..60).map(|i| (i * 3, (i % 7) * 5)).collect();
        assert!(trace(&zigzag, 20, 1.0).is_empty());
        let line: Vec<_> = (0..100).map(|i| ((i - 50i32).abs() * 6, i % 4)).collect();
        assert!(trace(&line, 12, 1.0).is_empty());
    }

    #[test]
    fn following_straight_sides_around_a_window_is_not_a_circle() {
        let mut path = vec![];
        for &(x, y, dx, dy) in &[(0, 0, 8, 0), (80, 0, 0, 8), (80, 80, -8, 0), (0, 80, 0, -8)] {
            path.extend((0..10).map(|i| (x + i * dx, y + i * dy)));
        }
        path.push((0, 0));
        assert!(trace(&path, 12, 1.0).is_empty());
    }

    #[test]
    fn narrow_diagonal_returns_and_triangles_are_not_circles() {
        let diagonal: Vec<_> = oval(97., 28., 1.0, 40, 0.1)
            .into_iter()
            .map(|(x, y)| (x - y, x + y))
            .collect();
        assert!(trace(&diagonal, 15, 1.0).is_empty());
        let triangle = [
            (0, 0),
            (12, 0),
            (24, 0),
            (36, 0),
            (48, 0),
            (60, 0),
            (54, 10),
            (48, 21),
            (42, 31),
            (36, 42),
            (30, 52),
            (24, 42),
            (18, 31),
            (12, 21),
            (6, 10),
            (0, 0),
        ];
        assert!(trace(&triangle, 15, 1.0).is_empty());
    }

    #[test]
    fn separate_movements_and_old_selections_do_not_join_into_a_loop() {
        let path = oval(47., 53., 1.0, 40, 0.1);
        assert!(trace(&path, 85, 1.0).is_empty());
        let mut gesture = CircleGesture::new(0, 0, 0, 1.0);
        for (i, &(x, y)) in path.iter().enumerate() {
            let t = i as u32 * 15 + if i > 18 { 800 } else { 0 };
            assert_eq!(gesture.sample(x, y, t), Outcome::Continue);
        }
        assert_eq!(gesture.sample(48, 9, 6500), Outcome::Expired);
        let mut fresh = vec![(120, 90); 110];
        fresh.extend_from_slice(&path);
        assert_eq!(trace(&fresh, 20, 1.0).len(), 1);
    }

    #[test]
    fn diagonal_return_offset_one_pixel_must_not_translate() {
        // От (0,0) до (110,44) по наклонной прямой. На обратном пути
        // курсор на один пиксель ниже. В 0.2.4 возникает ложный круг.
        let mut path: Vec<(i32, i32)> = (0..=11).map(|i| (10 * i, 4 * i)).collect();
        path.extend((0..11).rev().map(|i| (10 * i, 4 * i + 1)));
        assert!(trace(&path, 14, 1.0).is_empty());
    }

    #[test]
    fn retracing_lines_with_small_offsets_never_fires() {
        for (dx, dy) in [(12, 0), (0, 12), (10, 4), (8, 8), (6, -9), (-7, 5)] {
            for offset in -3..=3 {
                for scale in [1.0, 1.5, 2.0] {
                    let mut path: Vec<(i32, i32)> = (0..=16).map(|i| (dx * i, dy * i)).collect();
                    let shift = if dx == 0 { (offset, 0) } else { (0, offset) };
                    path.extend((0..16).rev().map(|i| (dx * i + shift.0, dy * i + shift.1)));
                    assert!(trace(&path, 14, scale).is_empty());
                }
            }
        }
    }
}
