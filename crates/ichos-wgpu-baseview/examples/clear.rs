//! Clears a window to red with wgpu: the smallest check that a surface shows.
//! `cargo run -p ichos-wgpu-baseview --example clear` (add `-- --vsync` to
//! wait for the display before presenting).

use ichos_wgpu_baseview::{App, Frame, WgpuWindow, WgpuWindowSettings, wgpu};

struct Clear;

impl App for Clear {
    fn render(&mut self, frame: &mut Frame<'_>) {
        let device = &frame.gpu.device;
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: frame.target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::RED),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        frame.gpu.queue.submit([encoder.finish()]);
    }
}

fn main() {
    let settings = WgpuWindowSettings {
        title: "wgpu clear".into(),
        vsync: std::env::args().any(|a| a == "--vsync"),
        ..Default::default()
    };
    WgpuWindow::run(settings, Clear).expect("window");
}
