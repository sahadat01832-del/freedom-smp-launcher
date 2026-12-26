//! The performance overlay (Horizon's Overlay setting): frames per second,
//! frame, CPU and GPU times, and a graph of recent frame times.
use crate::{
    graphics::Overlay,
    hud::{HudAtlas, HudBatch, rgba},
    text::Text,
};
use std::collections::VecDeque;

const HISTORY: usize = 160;

#[derive(Default)]
pub struct FrameGraph {
    /// Frame, CPU and GPU milliseconds of recent frames, oldest first.
    frames: VecDeque<(f32, f32, f32)>,
    /// Live `(visible_sections, total_loaded_sections)` from CPU VisGraph BFS culling.
    sections: Option<(u32, u32)>,
}
impl FrameGraph {
    pub fn record(&mut self, frame_ms: f32, cpu_ms: f32, gpu_ms: Option<f32>) {
        let gpu = gpu_ms.unwrap_or_else(|| self.frames.back().map_or(0.0, |f| f.2));
        if self.frames.len() == HISTORY {
            self.frames.pop_front();
        }
        self.frames.push_back((frame_ms, cpu_ms, gpu));
    }
    pub fn record_sections(&mut self, visible: u32, total: u32) {
        self.sections = (total > 0).then_some((visible, total));
    }
    pub fn draw(&self, mode: Overlay, batch: &mut HudBatch, atlas: &HudAtlas) {
        if mode == Overlay::Off || self.frames.is_empty() {
            return;
        }
        let n = self.frames.len() as f32;
        let avg = |f: fn(&(f32, f32, f32)) -> f32| self.frames.iter().map(f).sum::<f32>() / n;
        let (frame, cpu, gpu) = (avg(|f| f.0), avg(|f| f.1), avg(|f| f.2));
        let worst = self.frames.iter().map(|f| f.0).fold(0.0f32, f32::max);
        let mut lines = vec![
            format!("{:.0} fps", 1000.0 / frame.max(0.001)),
            format!("frame {frame:.1} ms  max {worst:.1}"),
            format!("cpu {cpu:.1}  gpu {gpu:.1} ms"),
        ];
        if let Some((vis, tot)) = self.sections {
            let culled_pct = ((tot.saturating_sub(vis)) * 100) / tot.max(1);
            lines.push(format!("Sec: {vis}/{tot} ({culled_pct}% culled)"));
        }
        if mode == Overlay::Fps {
            let fps = 1000.0 / frame.max(0.001);
            let label = format!("{fps:.0} FPS");
            let tw = atlas.font.width(&label);
            let pill_w = tw + 18.0;
            let pill_h = 14.0;
            let px = 6.0;
            let py = 6.0;
            let dot_col = if fps >= 50.0 {
                rgba(34, 197, 94, 255)
            } else if fps >= 30.0 {
                rgba(245, 166, 35, 255)
            } else {
                rgba(239, 68, 68, 255)
            };
            // Sleek Obsidian Smoked-Glass minimal FPS pill
            batch.fill(atlas, px, py, pill_w, pill_h, rgba(11, 16, 27, 190));
            batch.fill(atlas, px, py, pill_w, 1.0, rgba(255, 255, 255, 38));
            batch.fill(atlas, px, py + pill_h - 1.0, pill_w, 1.0, rgba(255, 255, 255, 24));
            batch.fill(atlas, px + 5.0, py + 5.0, 4.0, 4.0, dot_col);
            batch.text_styled(
                atlas,
                &Text::literal(label),
                px + 12.0,
                py + 3.0,
                rgba(248, 250, 252, 255),
                false,
            );
            return;
        }
        let width = 128.0f32.max(
            lines
                .iter()
                .map(|l| atlas.font.width(l))
                .fold(0.0, f32::max)
                + 6.0,
        );
        // Full graph/telemetry mode kept compact at top-left
        let x = 6.0;
        let y = 24.0;
        let graph = if mode == Overlay::Graph { 42.0 } else { 0.0 };
        batch.fill(
            atlas,
            x,
            y,
            width,
            4.0 + lines.len() as f32 * 10.0 + graph,
            rgba(0, 0, 0, 144),
        );
        for (i, line) in lines.iter().enumerate() {
            let color = if i == 0 {
                rgba(255, 255, 255, 255)
            } else if i == 3 {
                rgba(140, 230, 170, 255)
            } else {
                rgba(200, 200, 200, 255)
            };
            batch.text_styled(
                atlas,
                &Text::literal(line.clone()),
                x + 3.0,
                y + 2.0 + i as f32 * 10.0,
                color,
                true,
            );
        }
        if mode != Overlay::Graph {
            return;
        }
        // Bars of frame time on a 0..33 ms scale; lines at 60 and 30 fps.
        let (gy, gh) = (y + 2.0 + lines.len() as f32 * 10.0 + 2.0, 36.0);
        let scale = gh / 33.3;
        let bar = (width - 6.0) / HISTORY as f32;
        for (i, &(ms, cpu, _)) in self.frames.iter().enumerate() {
            let height = (ms * scale).min(gh);
            let bx = x + 3.0 + i as f32 * bar;
            let color = if ms > 33.3 {
                rgba(240, 90, 80, 255)
            } else if ms > 16.7 {
                rgba(240, 200, 90, 255)
            } else {
                rgba(110, 210, 120, 255)
            };
            batch.fill(atlas, bx, gy + gh - height, bar.max(1.0), height, color);
            let cpu_height = (cpu * scale).min(height);
            batch.fill(
                atlas,
                bx,
                gy + gh - cpu_height,
                bar.max(1.0),
                cpu_height,
                rgba(80, 140, 230, 200),
            );
        }
        for target in [16.7, 33.3] {
            let ly = gy + gh - target * scale;
            batch.fill(
                atlas,
                x + 3.0,
                ly,
                width - 6.0,
                1.0,
                rgba(255, 255, 255, 90),
            );
        }
    }
}
