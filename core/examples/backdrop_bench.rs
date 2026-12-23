use lite_ui::{glass, Canvas, tiny_skia::Pixmap, Text, Weight, rgba};
fn main(){ lite_core::theme::init(); let mut pm=Pixmap::new(1024,600).unwrap();
 for _ in 0..3 { let t=std::time::Instant::now(); let mut cv=Canvas::new(pm.as_mut(),0,0,1024,600); glass::backdrop(&mut cv,(1024,600),28.0); eprintln!("backdrop {:?}",t.elapsed());
 let t=std::time::Instant::now(); lite_ui::canvas::fill_rect(&mut cv,0.,0.,1024.,600.,rgba(8,10,16,0.42)); eprintln!("shade {:?}",t.elapsed()); }
 let mut tx=Text::new(); for _ in 0..2 { let t=std::time::Instant::now(); let mut cv=Canvas::new(pm.as_mut(),0,0,1024,600); tx.draw(&mut cv,"12:34",100.,200.,90.,Weight::Medium,rgba(255,255,255,1.0)); eprintln!("clock {:?}",t.elapsed());
 let t=std::time::Instant::now(); lite_ui::icon::draw(&mut cv,"ui/bell",50.,50.,16.,rgba(255,255,255,1.0)); eprintln!("icon {:?}",t.elapsed()); } }
