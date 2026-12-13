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
        create_app: AppCreator,
    ) -> Result<(), anyhow::Error> {
        let egui_context = egui::Context::default();
        let app = create_app(&egui_context);

        let mut runner = EventLoopRunner {
            egui_context,
            viewport_builder: viewport,
            app,
            active_window: None,
            texture_cache: HashMap::new(),
            vello_resources: vello_cpu::Resources::new(),
            next_repaint_at: None,
        };

        let event_loop = EventLoop::new()?;

        event_loop.set_control_flow(ControlFlow::Wait);
        event_loop.run_app(&mut runner)?;

        Ok(())
    }
}

struct ActiveWindow {
    window: Rc<Window>,
    _softbuffer_context: Context<Rc<Window>>,
    window_surface: Surface<Rc<Window>, Rc<Window>>,
    egui_winit_state: egui_winit::State,
    canvas: RenderContext,
    frame_buffer: Pixmap,
}

struct EventLoopRunner {
    egui_context: egui::Context,
    viewport_builder: egui::ViewportBuilder,
    app: Box<dyn App + 'static>,
    active_window: Option<ActiveWindow>,
    texture_cache: HashMap<egui::TextureId, Arc<Pixmap>>,
    vello_resources: vello_cpu::Resources,
    next_repaint_at: Option<Instant>,
}

impl EventLoopRunner {
    fn render_frame(&mut self, event_loop: &ActiveEventLoop) {
        let Some(active) = self.active_window.as_mut() else {
            return;
        };

        let physical_size = active.window.inner_size();

        let (Some(surface_width), Some(surface_height)) = (
            NonZeroU32::new(physical_size.width),
            NonZeroU32::new(physical_size.height),
        ) else {
            return;
        };

        if active
            .window_surface
            .resize(surface_width, surface_height)
            .is_err()
        {
            return;
        }

        let (width, height) = (physical_size.width as u16, physical_size.height as u16);

        let egui_input = active.egui_winit_state.take_egui_input(&active.window);

        let mut frame_output = self
            .egui_context
            .run_ui(egui_input, |ui| self.app.ui(ui, &active.window));

        let pixels_per_point = frame_output.pixels_per_point;

        if self.egui_context.has_requested_repaint() {
            active.window.request_redraw();
        }

        active
            .egui_winit_state
            .handle_platform_output(&active.window, frame_output.platform_output);

        if let Some(root_viewport) = frame_output.viewport_output.get(&egui::ViewportId::ROOT) {
            Self::apply_window_commands(&root_viewport.commands, &active.window, event_loop);

            let repaint_delay = root_viewport.repaint_delay;

            if repaint_delay > Duration::ZERO {
                let capped_delay = repaint_delay.min(Duration::from_hours(12));

                if let Some(scheduled_time) = Instant::now().checked_add(capped_delay) {
                    self.next_repaint_at = Some(
                        self.next_repaint_at
                            .map_or(scheduled_time, |earlier| earlier.min(scheduled_time)),
                    );
                }
            }
        }

        if active.canvas.width() != width || active.canvas.height() != height {
            active.canvas = RenderContext::new(width, height);
        } else {
            active.canvas.reset();
        }

        Self::sync_textures(&mut self.texture_cache, &mut frame_output.textures_delta);

        let primitives = self
            .egui_context
            .tessellate(frame_output.shapes, pixels_per_point);

        active.canvas.set_paint(Color::BLACK);

        active
            .canvas
            .fill_rect(&Rect::new(0.0, 0.0, width as f64, height as f64));

        Self::draw_egui_meshes(
            &mut active.canvas,
            &self.texture_cache,
            primitives,
            pixels_per_point,
        );

        if active.frame_buffer.width() != width || active.frame_buffer.height() != height {
            active.frame_buffer.resize(width, height);
        }

        active
            .canvas
            .render(&mut active.frame_buffer, &mut self.vello_resources);

        Self::present_frame(&mut active.window_surface, &active.frame_buffer);
    }

    fn present_frame(
        window_surface: &mut Surface<Rc<Window>, Rc<Window>>,
        frame_buffer: &Pixmap,
    ) {
        let Ok(mut surface_buffer) = window_surface.buffer_mut() else {
            return;
        };

        for (target_pixel, &[red, green, blue, _alpha]) in surface_buffer
            .iter_mut()
            .zip(frame_buffer.data_as_u8_slice().as_chunks::<4>().0)
        {
            *target_pixel = ((red as u32) << 16) | ((green as u32) << 8) | (blue as u32);
        }

        let _ = surface_buffer.present();
    }

    fn draw_egui_meshes(
        canvas: &mut RenderContext,
        texture_cache: &HashMap<egui::TextureId, Arc<Pixmap>>,
        primitives: Vec<ClippedPrimitive>,
        pixels_per_point: f32,
    ) {
        for clipped in primitives {
            let Primitive::Mesh(mesh) = clipped.primitive else {
                continue;
            };

            let mesh_texture = texture_cache.get(&mesh.texture_id);

            for &[i0, i1, i2] in mesh.indices.as_chunks::<3>().0 {
                let vertex0 = mesh.vertices[i0 as usize];
                let vertex1 = mesh.vertices[i1 as usize];
                let vertex2 = mesh.vertices[i2 as usize];

                let [red, green, blue, alpha] = vertex0.color.to_srgba_unmultiplied();
                if alpha == 0 {
                    continue;
                }

                let screen_p0 = Point::new(
                    (vertex0.pos.x * pixels_per_point) as f64,
                    (vertex0.pos.y * pixels_per_point) as f64,
                );
                let screen_p1 = Point::new(
                    (vertex1.pos.x * pixels_per_point) as f64,
                    (vertex1.pos.y * pixels_per_point) as f64,
                );
                let screen_p2 = Point::new(
                    (vertex2.pos.x * pixels_per_point) as f64,
                    (vertex2.pos.y * pixels_per_point) as f64,
                );

                let mut triangle_path = BezPath::new();

                triangle_path.move_to(screen_p0);

                triangle_path.line_to(screen_p1);
                triangle_path.line_to(screen_p2);

                triangle_path.close_path();

                let fill_color = Color::from_rgba8(red, green, blue, alpha);

                if let Some(texture) = mesh_texture {
                    let (tex_width, tex_height) = (texture.width() as f64, texture.height() as f64);

                    let tex_p0 = Point::new(
                        vertex0.uv.x as f64 * tex_width,
                        vertex0.uv.y as f64 * tex_height,
                    );

                    let tex_p1 = Point::new(
                        vertex1.uv.x as f64 * tex_width,
                        vertex1.uv.y as f64 * tex_height,
                    );

                    let tex_p2 = Point::new(
                        vertex2.uv.x as f64 * tex_width,
                        vertex2.uv.y as f64 * tex_height,
                    );

                    if let Some(texture_to_screen) = Self::map_texture_triangle_to_screen(
                        screen_p0, screen_p1, screen_p2, tex_p0, tex_p1, tex_p2,
                    ) {
                        canvas.set_paint_transform(texture_to_screen);

                        canvas.set_tint(Some(Tint {
                            color: fill_color,
                            mode: TintMode::Multiply,
                        }));

                        canvas.set_paint(Image {
                            image: ImageSource::Pixmap(texture.clone()),
                            sampler: ImageSampler::default(),
                        });

                        canvas.fill_path(&triangle_path);

                        canvas.reset_paint_transform();

                        canvas.reset_tint();

                        continue;
                    }
                }

                canvas.set_paint(fill_color);

                canvas.fill_path(&triangle_path);
            }
        }
    }

    fn egui_image_to_pixmap(image: &egui::ColorImage) -> Arc<Pixmap> {
        let mut pixmap = Pixmap::new(image.width() as u16, image.height() as u16);

        pixmap
            .data_as_u8_slice_mut()
            .copy_from_slice(bytemuck::cast_slice(image.pixels()));

        Arc::new(pixmap)
    }

    fn map_texture_triangle_to_screen(
        screen_p0: Point,
        screen_p1: Point,
        screen_p2: Point,
        tex_p0: Point,
        tex_p1: Point,
        tex_p2: Point,
    ) -> Option<Affine> {
        let unit_to_texture = Affine::new([
            tex_p1.x - tex_p0.x,
            tex_p1.y - tex_p0.y,
            tex_p2.x - tex_p0.x,
            tex_p2.y - tex_p0.y,
            tex_p0.x,
            tex_p0.y,
        ]);
        if unit_to_texture.determinant().abs() < 1e-8 {
            return None;
        }

        let unit_to_screen = Affine::new([
            screen_p1.x - screen_p0.x,
            screen_p1.y - screen_p0.y,
            screen_p2.x - screen_p0.x,
            screen_p2.y - screen_p0.y,
            screen_p0.x,
            screen_p0.y,
        ]);

        Some(unit_to_screen * unit_to_texture.inverse())
    }

    fn sync_textures(
        texture_cache: &mut HashMap<egui::TextureId, Arc<Pixmap>>,
        textures_delta: &mut egui::TexturesDelta,
    ) {
        for (texture_id, image_deltas) in &textures_delta.set {
            for image_delta in image_deltas {
                let egui::ImageData::Color(color_image) = &image_delta.image;

                if let Some([dest_x, dest_y]) = image_delta.pos {
                    if let Some(existing_texture) = texture_cache.get_mut(texture_id) {
                        Self::patch_pixmap_region(
                            Arc::make_mut(existing_texture),
                            color_image,
                            dest_x,
                            dest_y,
                        );
                    }
                } else {
                    texture_cache.insert(*texture_id, Self::egui_image_to_pixmap(color_image));
                }
            }
        }

        for texture_id in &textures_delta.free {
            texture_cache.remove(texture_id);
        }

        textures_delta.clear();
    }

    fn patch_pixmap_region(
        target_pixmap: &mut Pixmap,
        patch_image: &egui::ColorImage,
        dest_x: usize,
        dest_y: usize,
    ) {
        let (target_width, target_height) = (
            target_pixmap.width() as usize,
            target_pixmap.height() as usize,
        );

        let (patch_width, patch_height) = (patch_image.width(), patch_image.height());

        let clipped_width = patch_width.min(target_width.saturating_sub(dest_x));
        let clipped_height = patch_height.min(target_height.saturating_sub(dest_y));

        if clipped_width == 0 {
            return;
        }

        let source_bytes: &[u8] = bytemuck::cast_slice(patch_image.pixels());
        let target_bytes = target_pixmap.data_as_u8_slice_mut();

        let row_bytes = clipped_width * 4;

        for row in 0..clipped_height {
            let source_offset = row * patch_width * 4;
            let target_offset = ((dest_y + row) * target_width + dest_x) * 4;

            target_bytes[target_offset..target_offset + row_bytes]
                .copy_from_slice(&source_bytes[source_offset..source_offset + row_bytes]);
        }
    }

    fn apply_window_commands(
        commands: &[ViewportCommand],
        window: &Window,
        event_loop: &ActiveEventLoop,
    ) {
        for command in commands {
            match command {
                ViewportCommand::StartDrag => {
                    let _ = window.drag_window();
                }
                ViewportCommand::Minimized(minimized) => window.set_minimized(*minimized),
                ViewportCommand::Maximized(maximized) => window.set_maximized(*maximized),
                ViewportCommand::Close => event_loop.exit(),
                _ => {}
            }
        }
    }

    fn init_window(&self, event_loop: &ActiveEventLoop) -> anyhow::Result<ActiveWindow> {
        let window = Rc::new(egui_winit::create_window(
            &self.egui_context,
            event_loop,
            &self.viewport_builder,
        )?);

        let softbuffer_context =
            Context::new(window.clone()).map_err(|err| anyhow::anyhow!("{err}"))?;

        let window_surface = Surface::new(&softbuffer_context, window.clone())
            .map_err(|err| anyhow::anyhow!("{err}"))?;

        let egui_winit_state = egui_winit::State::new(
            self.egui_context.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            Some(winit::window::Theme::Dark),
            None,
        );

        let physical_size = window.inner_size();

        let (width, height) = (
            (physical_size.width as u16).max(1),
            (physical_size.height as u16).max(1),
        );

        Ok(ActiveWindow {
            window,
            _softbuffer_context: softbuffer_context,
            window_surface,
            egui_winit_state,
            canvas: RenderContext::new(width, height),
            frame_buffer: Pixmap::new(width, height),
        })
    }
}

impl ApplicationHandler for EventLoopRunner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.active_window.is_some() {
            return;
        }

        match self.init_window(event_loop) {
            Ok(active_window) => self.active_window = Some(active_window),
            Err(_) => event_loop.exit(),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(active) = self.active_window.as_mut() else {
            return;
        };

        let mut needs_redraw = active
            .egui_winit_state
            .on_window_event(&active.window, &event)
            .repaint;

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ScaleFactorChanged { .. } => needs_redraw = true,
            WindowEvent::RedrawRequested => {
                self.render_frame(event_loop);
                return;
            }
            _ => {}
        }

        if needs_redraw && let Some(active) = &self.active_window {
            active.window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();

        match self.next_repaint_at {
            Some(deadline) if deadline <= now => {
                self.next_repaint_at = None;

                event_loop.set_control_flow(ControlFlow::Wait);
                
                if let Some(active) = &self.active_window {
                    active.window.request_redraw();
                }
            }
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.app.on_exit();
    }
}
