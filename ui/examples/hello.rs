//! The smallest lite-ui app: a 30 px bar on top of the screen with one word.
//! `cargo run --example hello` inside a sway session.

use lite_ui::app::{self, App, Cx, Id, LayerSpec};
use lite_ui::{rgba, Canvas, Text, Weight};

struct Hello {
    text: Text,
}

impl App for Hello {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        cv.fill(rgba(20, 23, 32, 1.0));
        self.text.draw(cv, "Hello", 12.0, 20.0, 14.0, Weight::Regular, rgba(255, 255, 255, 1.0));
    }
}

fn main() {
    app::run("hello", |cx: &mut Cx<Hello>| {
        cx.create(LayerSpec::bar(30));
        Hello { text: Text::new() }
    });
}
