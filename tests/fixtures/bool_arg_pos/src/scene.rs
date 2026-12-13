pub struct Scene;

impl Scene {
    pub fn draw(&self, wireframe: bool) -> u8 {
        u8::from(wireframe)
    }
}

pub fn render(scene: &Scene, fast: bool) -> u8 {
    scene.draw(fast) + u8::from(fast)
}

pub fn frame(scene: &Scene) -> u8 {
    render(scene, true) + scene.draw(false) + Scene::draw(scene, true)
}
