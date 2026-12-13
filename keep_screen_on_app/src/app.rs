use winit::window::Window;

pub trait App {
    fn ui(&mut self, ui: &mut egui::Ui, window: &Window);

    fn on_exit(&mut self);
}
