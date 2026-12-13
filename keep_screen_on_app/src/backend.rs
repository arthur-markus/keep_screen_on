use std::collections::HashMap;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{ClippedPrimitive, ViewportCommand, epaint::Primitive};
use softbuffer::{Context, Surface};
use vello_cpu::kurbo::{Affine, BezPath, Point, Rect};
use vello_cpu::peniko::{Color, ImageSampler};
use vello_cpu::{Image, ImageSource, Pixmap, RenderContext, Tint, TintMode};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::app::App;

pub struct Backend;

pub type AppCreator = Box<dyn FnOnce(&egui::Context) -> Box<dyn App + 'static>>;

impl Backend {
    pub fn new() -> Self {
        Self
    }

    pub fn run(
        &mut self,
        viewport: egui::ViewportBuilder,
        cc: AppCreator,
    ) -> Result<(), anyhow::Error> {
        let egui_ctx = egui::Context::default();
        let app = cc(&egui_ctx);

        let mut runner = Runner {
            egui_ctx,
            viewport,
            app,
            state: None,
            textures: HashMap::new(),
            resources: vello_cpu::Resources::new(),
            repaint_deadline: None,
        };

        let event_loop = EventLoop::new()?;
        event_loop.set_control_flow(ControlFlow::Wait);
        event_loop.run_app(&mut runner)?;

        Ok(())
    }
}

struct WindowState {
    window: Rc<Window>,
    _sb_ctx: Context<Rc<Window>>,
    surface: Surface<Rc<Window>, Rc<Window>>,
    egui_winit: egui_winit::State,
    render_ctx: RenderContext,
    pixmap: Pixmap,
}

struct Runner {
    egui_ctx: egui::Context,
    viewport: egui::ViewportBuilder,
    app: Box<dyn App + 'static>,
    state: Option<WindowState>,
    textures: HashMap<egui::TextureId, Arc<Pixmap>>,
    resources: vello_cpu::Resources,
    repaint_deadline: Option<Instant>,
}

impl Runner {
    fn render(&mut self, event_loop: &ActiveEventLoop) {
        let Some(state) = self.state.as_mut() else {
            return;
        };

        let size = state.window.inner_size();
        let (Some(w_nz), Some(h_nz)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return;
        };

        if state.surface.resize(w_nz, h_nz).is_err() {
            return;
        }

        let (w, h) = (size.width as u16, size.height as u16);

        let raw_input = state.egui_winit.take_egui_input(&state.window);
        let mut full_output = self
            .egui_ctx
            .run_ui(raw_input, |ctx| self.app.ui(ctx, &state.window));

        let ppp = full_output.pixels_per_point;

        if self.egui_ctx.has_requested_repaint() {
            state.window.request_redraw();
        }

        state
            .egui_winit
            .handle_platform_output(&state.window, full_output.platform_output);

        if let Some(root_viewport) = full_output.viewport_output.get(&egui::ViewportId::ROOT) {
            Self::handle_viewport_commands(&root_viewport.commands, &state.window, event_loop);

            let delay = root_viewport.repaint_delay;
            if delay > Duration::ZERO {
                let clamped = delay.min(Duration::from_hours(12));
                if let Some(target) = Instant::now().checked_add(clamped) {
                    self.repaint_deadline = Some(
                        self.repaint_deadline
                            .map_or(target, |existing| existing.min(target)),
                    );
                }
            }
        }

        if state.render_ctx.width() != w || state.render_ctx.height() != h {
            state.render_ctx = RenderContext::new(w, h);
        } else {
            state.render_ctx.reset();
        }

        Self::apply_textures_delta(&mut self.textures, &mut full_output.textures_delta);

        let primitives = self.egui_ctx.tessellate(full_output.shapes, ppp);

        state.render_ctx.set_paint(Color::BLACK);
        state
            .render_ctx
            .fill_rect(&Rect::new(0.0, 0.0, w as f64, h as f64));

        Self::paint_primitives(&mut state.render_ctx, &self.textures, primitives, ppp);

        if state.pixmap.width() != w || state.pixmap.height() != h {
            state.pixmap.resize(w, h);
        }

        state.render_ctx.render(&mut state.pixmap, &mut self.resources);

        let Ok(mut buffer) = state.surface.buffer_mut() else {
            return;
        };

        for (dst, px) in buffer
            .iter_mut()
            .zip(state.pixmap.data_as_u8_slice().as_chunks::<4>().0)
        {
            *dst = ((px[0] as u32) << 16) | ((px[1] as u32) << 8) | (px[2] as u32);
        }

        let _ = buffer.present();
    }

    fn paint_primitives(
        render_ctx: &mut RenderContext,
        textures: &HashMap<egui::TextureId, Arc<Pixmap>>,
        primitives: Vec<ClippedPrimitive>,
        ppp: f32,
    ) {
        for clipped in primitives {
            let Primitive::Mesh(mesh) = clipped.primitive else {
                continue;
            };

            let texture = textures.get(&mesh.texture_id);

            for triangle in mesh.indices.as_chunks::<3>().0 {
                let v0 = mesh.vertices[triangle[0] as usize];
                let v1 = mesh.vertices[triangle[1] as usize];
                let v2 = mesh.vertices[triangle[2] as usize];

                let [r, g, b, a] = v0.color.to_srgba_unmultiplied();
                if a == 0 {
                    continue;
                }

                let p0 = Point::new((v0.pos.x * ppp) as f64, (v0.pos.y * ppp) as f64);
                let p1 = Point::new((v1.pos.x * ppp) as f64, (v1.pos.y * ppp) as f64);
                let p2 = Point::new((v2.pos.x * ppp) as f64, (v2.pos.y * ppp) as f64);

                let mut path = BezPath::new();
                path.move_to(p0);
                path.line_to(p1);
                path.line_to(p2);
                path.close_path();

                let color = Color::from_rgba8(r, g, b, a);

                if let Some(tex) = texture {
                    let (tw, th) = (tex.width() as f64, tex.height() as f64);
                    let uv0 = Point::new(v0.uv.x as f64 * tw, v0.uv.y as f64 * th);
                    let uv1 = Point::new(v1.uv.x as f64 * tw, v1.uv.y as f64 * th);
                    let uv2 = Point::new(v2.uv.x as f64 * tw, v2.uv.y as f64 * th);

                    if let Some(affine) = Self::triangle_uv_to_screen(p0, p1, p2, uv0, uv1, uv2) {
                        render_ctx.set_paint_transform(affine);
                        render_ctx.set_tint(Some(Tint {
                            color,
                            mode: TintMode::Multiply,
                        }));
                        render_ctx.set_paint(Image {
                            image: ImageSource::Pixmap(tex.clone()),
                            sampler: ImageSampler::default(),
                        });
                        render_ctx.fill_path(&path);
                        render_ctx.reset_paint_transform();
                        render_ctx.reset_tint();
                        continue;
                    }
                }

                render_ctx.set_paint(color);
                render_ctx.fill_path(&path);
            }
        }
    }

    fn color_image_to_pixmap(img: &egui::ColorImage) -> Arc<Pixmap> {
        let mut pixmap = Pixmap::new(img.width() as u16, img.height() as u16);
        for (chunk, px) in pixmap
            .data_as_u8_slice_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(img.pixels())
        {
            *chunk = px.to_array();
        }
        Arc::new(pixmap)
    }

    fn triangle_uv_to_screen(
        p0: Point,
        p1: Point,
        p2: Point,
        uv0: Point,
        uv1: Point,
        uv2: Point,
    ) -> Option<Affine> {
        let uv_from_unit = Affine::new([
            uv1.x - uv0.x,
            uv1.y - uv0.y,
            uv2.x - uv0.x,
            uv2.y - uv0.y,
            uv0.x,
            uv0.y,
        ]);
        if uv_from_unit.determinant().abs() < 1e-8 {
            return None;
        }

        let p_from_unit = Affine::new([
            p1.x - p0.x,
            p1.y - p0.y,
            p2.x - p0.x,
            p2.y - p0.y,
            p0.x,
            p0.y,
        ]);
        Some(p_from_unit * uv_from_unit.inverse())
    }

    fn apply_textures_delta(
        textures: &mut HashMap<egui::TextureId, Arc<Pixmap>>,
        delta: &mut egui::TexturesDelta,
    ) {
        for (id, image_deltas) in &delta.set {
            for image_delta in image_deltas {
                let egui::ImageData::Color(color_image) = &image_delta.image;
                if let Some([x, y]) = image_delta.pos {
                    if let Some(existing) = textures.get_mut(id) {
                        let pixmap = Arc::make_mut(existing);
                        let (tex_w, tex_h) = (pixmap.width() as usize, pixmap.height() as usize);
                        let dst = pixmap.data_as_u8_slice_mut();

                        for py in 0..color_image.height() {
                            let dst_y = y + py;
                            if dst_y >= tex_h {
                                break;
                            }
                            for px in 0..color_image.width() {
                                let dst_x = x + px;
                                if dst_x >= tex_w {
                                    break;
                                }
                                let offset = (dst_y * tex_w + dst_x) * 4;
                                dst[offset..offset + 4]
                                    .copy_from_slice(&color_image[(px, py)].to_array());
                            }
                        }
                    }
                } else {
                    textures.insert(*id, Self::color_image_to_pixmap(color_image));
                }
            }
        }

        for id in &delta.free {
            textures.remove(id);
        }

        delta.clear();
    }

    fn handle_viewport_commands(
        commands: &[ViewportCommand],
        window: &Window,
        event_loop: &ActiveEventLoop,
    ) {
        for cmd in commands {
            match cmd {
                ViewportCommand::StartDrag => {
                    let _ = window.drag_window();
                }
                ViewportCommand::Minimized(minimize) => window.set_minimized(*minimize),
                ViewportCommand::Maximized(maximize) => window.set_maximized(*maximize),
                ViewportCommand::Close => event_loop.exit(),
                _ => {}
            }
        }
    }
    fn create_window_state(&self, event_loop: &ActiveEventLoop) -> anyhow::Result<WindowState> {
        let window = Rc::new(egui_winit::create_window(
            &self.egui_ctx,
            event_loop,
            &self.viewport,
        )?);
        let sb_ctx = Context::new(window.clone()).map_err(|e| anyhow::anyhow!("{e}"))?;
        let surface = Surface::new(&sb_ctx, window.clone()).map_err(|e| anyhow::anyhow!("{e}"))?;
        let egui_winit = egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            Some(winit::window::Theme::Dark),
            None,
        );

        let size = window.inner_size();
        let (w, h) = ((size.width as u16).max(1), (size.height as u16).max(1));

        Ok(WindowState {
            window,
            _sb_ctx: sb_ctx,
            surface,
            egui_winit,
            render_ctx: RenderContext::new(w, h),
            pixmap: Pixmap::new(w, h),
        })
    }
}

impl ApplicationHandler for Runner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }

        match self.create_window_state(event_loop) {
            Ok(state) => self.state = Some(state),
            Err(_) => event_loop.exit(),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(state) = self.state.as_mut() else {
            return;
        };

        let mut redraw = state.egui_winit.on_window_event(&state.window, &event).repaint;

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ScaleFactorChanged { .. } => redraw = true,
            WindowEvent::RedrawRequested => {
                self.render(event_loop);
                return;
            }
            _ => {}
        }

        if redraw && let Some(state) = &self.state {
            state.window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();

        match self.repaint_deadline {
            Some(when) if when <= now => {
                self.repaint_deadline = None;
                event_loop.set_control_flow(ControlFlow::Wait);
                if let Some(state) = &self.state {
                    state.window.request_redraw();
                }
            }
            Some(when) => event_loop.set_control_flow(ControlFlow::WaitUntil(when)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.app.on_exit();
    }
}
