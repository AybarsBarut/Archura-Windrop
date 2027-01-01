// SPDX-License-Identifier: GPL-2.0-only
use super::*;
pub(super) fn disc(x: f32, y: f32, r: f32, c: u32) -> Div {
    at(x - r, y - r, r * 2., r * 2.).shape(Part::Dot, parts::ROUND).bg(rgb(c))
}
// Keep the drawing and the two caption lines in one composition. The
// lowest avatar replaces the search copy, without moving either guide.
const TOP_INSET: f32 = 24.;
const FOOTER: f32 = 74.;
pub(super) fn hub_y(h: f32) -> f32 {
    ((h + TOP_INSET - FOOTER) * 0.5).max(0.)
}

fn orbit(width: f32, h: f32) -> f32 {
    (hub_y(h) - TOP_INSET).min(width * 0.5 - 42.).max(32.)
}

// Split the space from the hub rim to the outer guide, not from its
// centre. Keep a little clearance from the halo at its widest on short panels.
fn guide_radii(outer: f32) -> [f32; 2] {
    [((29. + outer) * 0.5).max(53.).min(outer - 6.), outer]
}

// Reserve a common canvas even when the device list is temporarily empty.
fn radar_height(viewport: f32) -> f32 {
    (viewport - 54. - 12. - 60. - 8.).clamp(330., 334.)
}

#[::core::prelude::v1::test]
fn discovery_keeps_guides_and_center_still() {
    for viewport in [370., 406., 456., 650., 900.] {
        for width in [340., 394., 514.] {
            let h = radar_height(viewport) - 2.;
            let cy = hub_y(h);
            let outer = orbit(width, h);
            let [inner, _] = guide_radii(outer);
            assert_eq!(inner - 29., outer - inner);
            assert!(cy - outer >= TOP_INSET && cy + outer <= h - FOOTER);
            assert!(h - 42. - (cy + outer) >= 30.);
            assert_eq!(node(0, 1, outer), (0., outer));
            for n in 1..=8 {
                for i in 0..n {
                    let (dx, dy) = node(i,n,outer);
                    assert!((dx.hypot(dy) - outer).abs() < 0.001);
                    assert!(cy + dy >= 30. && cy + dy + 66. <= h - 7.9);
                }
            }
        }
    }
    let h = radar_height(650.) - 2.;
    assert_eq!((hub_y(h), orbit(394., h)), (141., 117.));
}

#[::core::prelude::v1::test]
fn transfer_feedback_is_independent_of_percentage() {
    use serde_json::json;
    for p in [0., 0.42, 1.] {
        assert!(nearby::transferring(&json!({"busy":true,"progress":p})));
        assert!(nearby::transferring(&json!({"ask":{"id":"a","receiving":true,"progress":p}})));
    }
    assert!(!nearby::transferring(&json!({"state":"sent","busy":true})));
    assert!(!nearby::transferring(&json!({"ask":{"id":"a"}})));
}

// Reserve real glyph extents rather than painting another solid patch under
// each label. Gaps in the vector paths also work on translucent themes.
#[derive(Clone,Copy)]
struct Caption { x:f32, y:f32, half:f32 }
impl Caption {
    fn contains(self,x:f32,y:f32)->bool {
        (self.x-x).abs()<self.half && (self.y-y).abs()<10.5
    }
}
// Use the same safe width for glyphs and the gap in the guide underneath.
// In a crowded orbit the next avatar can sit beside the preceding label.
pub(super) fn caption_width(dx: f32, dy: f32, w: f32, n: usize, r: f32) -> f32 {
    let side = dx.abs();
    let mut half = (w * 0.5 - side - 7.).min(69.);
    if n >= 4 && side > 1. {
        half = half.min(side - 4.);
    }
    if n >= 7 {
        for j in 0..n {
            let (x, y) = node(j, n, r);
            // The two baselines are +38 and +56, with 9 px of text on either side.
            let gap = (dy + 29. - y).max(y - dy - 65.).max(0.);
            if y > dy + 1. && gap < 29. {
                let clearance = (29. * 29. - gap * gap).sqrt();
                half = half.min((x - dx).abs() - clearance);
            }
        }
    }
    (2. * half).max(36.)
}
// Keep the bubble on its orbit. Slide a long caption inward within its
// half of the radar, using exactly the same bounds for painting and guide gaps.
pub(super) fn caption_box(dx:f32,dy:f32,w:f32,n:usize,r:f32)->(f32,f32){
    let limit=caption_width(dx,dy,w,n,r);
    if n<=2 && w>=320. {
        let width=if n==1 {170.} else {(w*0.5-16.).min(170.)};
        let edge=(w-width)*0.5-8.;
        return (dx.clamp(-edge,edge),width);
    }
    (dx,limit)
}

pub(super) fn compact_routes(count:&str,labels:&[serde_json::Value],fits:impl Fn(&str)->bool)->String{
    let mut shown=String::new();
    let mut best=count.to_owned();
    for (i,label) in labels.iter().enumerate(){
        if i>0 {shown.push_str(" · ");}
        shown.push_str(label.as_str().unwrap_or_default());
        let left=labels.len()-i-1;
        let suffix=if left>0 {format!(" +{left}")}else{String::new()};
        let full=format!("{count} · {shown}{suffix}");
        let short=format!("{shown}{suffix}");
        if fits(&full){best=full}
        else if fits(&short){best=short}
        else {break}
    }
    best
}

pub(super) fn radar_status(p:&serde_json::Value,width:f32,cx:&App)->String{
    if let Some(routes)=p["routeLabels"].as_array().filter(|_|nearby::field(p,"status").is_empty() && p["ask"].is_null() && p["confirmCancel"]!=true){
        return compact_routes(nearby::field(p,"onlineCount"),routes,|text|
            pages::measure_text(cx,text,11.5,FontWeight::NORMAL)+9.<=width);
    }
    whole_parts(&nearby::peer_status(p),|text|
        pages::measure_text(cx,text,11.5,FontWeight::NORMAL)+4.<=width).to_owned()
}
// Leave out the last parts of a status rather than cut one in half: without
// room for the speed, "Sending 42% · 48.5 MB/s" becomes "Sending 42%".
fn whole_parts(status:&str,fits:impl Fn(&str)->bool)->&str{
    let mut kept=status;
    while let Some((rest,last))=kept.rsplit_once(" · ") {
        // A speed gets the room of its longest form, or it would come and go
        // each time it passes 10 or 100.
        let speed=last.strip_suffix("B/s").and_then(|v|v.split_once(' '));
        if speed.map_or_else(||fits(kept),|(_,unit)|fits(&format!("{rest} · 888.8 {unit}B/s"))) {break}
        kept=rest;
    }
    kept
}

#[::core::prelude::v1::test]
fn a_status_drops_whole_parts_and_the_speed_does_not_flicker(){
    let at=|room:usize,s:&'static str|whole_parts(s,|t|t.chars().count()<=room);
    assert_eq!(at(24,"Sending 42% · 48.5 MB/s"),"Sending 42% · 48.5 MB/s");
    for speed in ["Sending 42% · 9.9 MB/s","Sending 42% · 48.5 MB/s","Sending 42% · 120.3 MB/s"] {
        assert_eq!(at(23,speed),"Sending 42%");
    }
    assert_eq!(at(5,"Sending 42%"),"Sending 42%");
    assert_eq!(at(10,"AirDrop · LocalSend · Quick Share"),"AirDrop");
}

#[::core::prelude::v1::test]
fn linked_caption_fits_both_edges_without_partial_protocols(){
    let routes=serde_json::json!(["AirDrop","LocalSend"]);
    let labels=routes.as_array().unwrap();
    for dx in [-154.,154.]{
        let (x,width)=caption_box(dx,45.,406.,2,160.);
        assert!(x.abs()+width/2.<=195.);
        assert!(x.abs()-width/2.>=7.);
        assert_eq!(compact_routes("2/2",labels,|s|s.chars().count() as f32*6.<=width),"2/2 · AirDrop · LocalSend");
    }
    assert_eq!(compact_routes("2/2",labels,|s|s.len()<=11),"AirDrop +1");
    assert_eq!(compact_routes("2/2",labels,|s|s.len()<=5),"2/2");
}
// Rings share the orbit, so a polygon only cuts inside it and no label moves.
fn ring_radii(outer:f32,count:usize)->Vec<f32> {
    match count {
        1 => vec![outer],
        2 => guide_radii(outer).to_vec(),
        n => (1..=n).map(|i|29.+(outer-29.)*i as f32/n as f32).collect(),
    }
}
fn polygon(center:Point<Pixels>,r:f32,shape:parts::Outline)->Option<Path> {
    let mut path=PathBuilder::fill();
    for i in 0..360 {
        let a=TAU*i as f32/360.;
        let k=r*shape.reach(a);
        let pt=center+point(px(k*a.cos()),px(k*a.sin()));
        if i==0 {path.move_to(pt)} else {path.line_to(pt)}
    }
    path.close();
    path.build().ok()
}
fn ground(x:f32,y:f32,r:f32,look:parts::Radar)->Option<Div> {
    let mut color=gpui::rgb(look.fill?);
    color.a=look.fill_alpha;
    Some(at(x-r,y-r,2.*r,2.*r).child(canvas(|_,_,_|(),move |b,_,win,_|{
        if let Some(shape)=polygon(b.center(),r,look.outline) {win.paint_path(shape,color);}
    }).size_full()))
}
// Squares on one fixed grid: neighbours meet exactly and never overlap.
fn squares(win:&mut Window,center:Point<Pixels>,side:f32,color:Rgba,points:impl Iterator<Item=(f32,f32)>) {
    let mut last=None;
    for (x,y) in points {
        let cell=((x/side).round() as i32,(y/side).round() as i32);
        if last==Some(cell) {continue;}
        last=Some(cell);
        let corner=center+point(px((cell.0 as f32-0.5)*side),px((cell.1 as f32-0.5)*side));
        win.paint_quad(fill(Bounds::new(corner,size(px(side),px(side))),color));
    }
}
fn styled_guide(x:f32,y:f32,r:f32,look:parts::Radar,labels:&[Caption])->Div {
    let blocked=labels.to_vec();
    let color=look.color.map_or_else(||rgb(EDGE),gpui::rgb);
    at(x-r,y-r,2.*r,2.*r).child(canvas(|_,_,_|(),move |b,_,win,_|{
        let steps=(r*6.).ceil() as usize;
        let place=|i:usize|{
            let a=TAU*i as f32/steps as f32;
            let k=r*look.outline.reach(a);
            (k*a.cos(),k*a.sin())
        };
        let free=|p:&(f32,f32)|!blocked.iter().any(|line|line.contains(p.0,p.1));
        let w=look.width;
        match look.line {
            parts::Line::None=>{}
            parts::Line::Pixel=>squares(win,b.center(),w,color,(0..steps).map(place).filter(free)),
            parts::Line::Dotted=>{
                let count=((TAU*r)/(w.max(1.)*4.)).round().max(8.) as usize;
                for i in 0..count {
                    let p=place(i*steps/count);
                    if !free(&p) {continue;}
                    let side=w.max(1.)*1.6;
                    let corner=b.center()+point(px(p.0-side/2.),px(p.1-side/2.));
                    win.paint_quad(fill(Bounds::new(corner,size(px(side),px(side))),color).corner_radii(px(side/2.)));
                }
            }
            line=>{
                let mut path=PathBuilder::stroke(px(w));
                let (mut pen,mut drawn)=(false,false);
                let dash=(6.*w.max(1.)*steps as f32/(TAU*r)).max(1.) as usize;
                for i in 0..=steps {
                    let p=place(i);
                    if !free(&p) || line==parts::Line::Dashed && (i/dash)%2==1 {pen=false;continue;}
                    let pt=b.center()+point(px(p.0),px(p.1));
                    if pen {path.line_to(pt);drawn=true;} else {path.move_to(pt);pen=true;}
                }
                if drawn && let Ok(shape)=path.build() {win.paint_path(shape,color);}
            }
        }
    }).size_full())
}
#[::core::prelude::v1::test]
fn theme_rings_stay_between_hub_and_orbit() {
    assert!(ring_radii(117.,0).is_empty());
    assert_eq!(ring_radii(117.,2),guide_radii(117.).to_vec());
    for n in 1..=5 {
        let all=ring_radii(117.,n);
        assert_eq!(all.len(),n);
        assert!((all[n-1]-117.).abs()<0.001 && all.iter().all(|r|*r>29.));
    }
}
fn guide(x:f32,y:f32,r:f32,thickness:f32,color:u32,labels:&[Caption])->Div {
    let blocked=labels.to_vec();
    at(x-r,y-r,2.*r,2.*r).child(canvas(|_,_,_|(),move |bounds,_,win,_|{
        let mut path=PathBuilder::stroke(px(thickness));
        let mut pen=false;
        let mut drawn=false;
        let steps=(r*1.8).ceil().max(80.) as usize;
        for i in 0..=steps {
            let angle=TAU*(i as f32/steps as f32);
            let (dy,dx)=angle.sin_cos();
            let (dx,dy)=(dx*r,dy*r);
            if blocked.iter().any(|line|line.contains(dx,dy)){
                pen=false;
                continue;
            }
            let pt=bounds.center()+point(px(dx),px(dy));
            if pen{path.line_to(pt); drawn=true;}else{path.move_to(pt);pen=true;}
        }
        if drawn && let Ok(shape)=path.build(){win.paint_path(shape,rgb(color));}
    }).size_full())
}

impl Ui {
    fn radar_captions(&self,width:f32,r:f32,cx:&App)->Vec<Caption> {
        let n=self.state.devices.len();
        if n == 0 { return Vec::new(); }
        let mut labels=vec![Caption{x:0.,y:46.,half:18.}];
        for (i,p) in self.state.devices.iter().enumerate(){
            let id=nearby::field(p,"id");
            let (dx,dy)=self.tracks.get(id).map_or_else(||node(i,n,r),|t|t.position(r,self.still));
            let (x,limit)=caption_box(dx,dy,width,n,r);
            let mut reserve=|label:&str,size,weight,max:f32,y|{
                if label.is_empty(){return;}
                let half=pages::measure_text(cx,label,size,weight).min(max)*0.5+5.;
                labels.push(Caption{x,y:dy+y,half});
            };
            reserve(nearby::field(p,"name"),12.5,FontWeight::MEDIUM,limit.min(124.),38.);
            if nearby::field(&p["ask"],"id").is_empty() || p["ask"]["receiving"]==true {
                reserve(&radar_status(p,limit,cx),11.5,FontWeight::NORMAL,limit,56.);
            }
        }
        labels
    }
}

#[::core::prelude::v1::test]
fn four_peer_bubbles_and_captions_have_clearance(){
    for (height,bubble) in [(330.,70.),(330.,76.),(334.,76.)] {
        let h=height-2.;
        let dy=node(1,4,orbit(394.,h)).1;
        let top=hub_y(h)-dy;
        let bottom=hub_y(h)+dy;
        assert!(bottom+66.<=h-7.99);
        assert!(top+55.+bubble+8.<bottom-29.);
        assert!(bottom-36.-bubble>top+66.+8.);
    }
    let width=caption_width(46.,-106.,394.,8,115.);
    assert!(width*0.5<=42.);
}
#[::core::prelude::v1::test]
fn transfer_labels_clear_hub(){
    for width in [340., 394., 406., 514.] {
        for h in [332., 342., 376., 428.] {
            let radius = orbit(width, h);
            for i in 0..4 {
                let (dx,dy) = node(i,4,radius);
                let half = caption_width(dx,dy,width,4,radius) / 2.;
                assert!((dx.hypot(dy) - radius).abs() < 0.001);
                assert!(dx.abs()-half >= 4. && dx.abs()+half <= width/2.-5.9);
                // Even the closest corner of the speed label clears the hub.
                assert!((dx.abs()-half).hypot((dy+56.).abs()-8.) > 30.);
            }
        }
    }
}
fn stage_height_for(mode: usize, count: usize, width: f32, layout: skin::Layout) -> f32 {
    if count == 0 {
        return 274.;
    }
    match mode {
        2 => {
            let cols = layout.resolve_grid_columns(width);
            let (card_h, gap) = layout.grid_metrics();
            let stride = card_h + gap;
            ((count.div_ceil(cols).min(3) as f32 * stride - gap).max(card_h)).min(352.)
        }
        _ => {
            let (row_h, gap) = layout.list_metrics();
            let stride = row_h + gap;
            ((count.min(6) as f32 * stride - gap).max(row_h)).min(352.)
        }
    }
}
#[cfg(test)]
fn stage_height(mode: usize, count: usize) -> f32 {
    stage_height_for(mode, count, 396., skin::Layout::default())
}
fn main_section_offsets(
    sections: [skin::MainSection; 3],
    nearby_h: f32,
    files_h: f32,
    recent_h: f32,
    gap: f32,
) -> (f32, f32, f32, f32) {
    use skin::MainSection::*;
    let mut y = if sections[0] == Nearby { 0. } else { 12. };
    let (mut nearby_y, mut files_y, mut recent_top) = (0., 0., 0.);
    for (idx, sec) in sections.into_iter().enumerate() {
        let h = match sec {
            Nearby => {
                nearby_y = y;
                nearby_h
            }
            Files => {
                files_y = y;
                files_h
            }
            Recent => {
                recent_top = y;
                recent_h
            }
        };
        y += h;
        if idx < 2 {
            y += gap;
        }
    }
    (nearby_y, files_y, recent_top, y)
}
// Leave the 12 px side margin under the last section. The recent list already
// ends with it: each 44 px row has a 56 px stride.
fn main_content_height(sections: [skin::MainSection; 3], end: f32) -> f32 {
    end + if sections[2] == skin::MainSection::Recent { 0. } else { 12. }
}
#[::core::prelude::v1::test]
fn main_content_keeps_one_margin_below_the_last_section() {
    use skin::MainSection::*;
    assert_eq!(main_content_height([Nearby, Files, Recent], 682.), 682.);
    assert_eq!(main_content_height([Recent, Nearby, Files], 682.), 694.);
    assert_eq!(main_content_height([Files, Recent, Nearby], 682.), 694.);
}
#[::core::prelude::v1::test]
fn compact_lists_fit_whole_rows_and_keep_the_first_history_action_visible(){
    assert_eq!(stage_height(1,4),276.);
    assert_eq!(stage_height(2,4),300.);
    for mode in [1,2]{
        let last=54.+stage_height(mode,4)+12.+92.+12.+44.+56.+44.;
        assert!(last<=700.-40.-10.);
    }
}
#[::core::prelude::v1::test]
fn section_offsets_preserve_default_and_never_overlap() {
    use skin::MainSection::*;
    assert_eq!(
        main_section_offsets([Nearby, Files, Recent], 386., 60., 212., 12.),
        (0., 398., 470., 682.)
    );
    for order in [
        [Nearby, Files, Recent],
        [Nearby, Recent, Files],
        [Files, Nearby, Recent],
        [Files, Recent, Nearby],
        [Recent, Nearby, Files],
        [Recent, Files, Nearby],
    ] {
        let (ny, fy, ry, full) = main_section_offsets(order, 386., 92., 212., 8.);
        let mut spans = [(ny, ny + 386.), (fy, fy + 92.), (ry, ry + 212.)];
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(spans[0].1 + 8. <= spans[1].0 + 0.001);
        assert!(spans[1].1 + 8. <= spans[2].0 + 0.001);
        assert!((spans[2].1 - full).abs() < 0.001);
    }
}
pub(super) fn node(i: usize, n: usize, r: f32) -> (f32, f32) {
    // A lone device sits at six o'clock, its name and protocol in the
    // space previously occupied by the search title and hint. Two flank
    // the hub just below its equator. Odd groups keep a lower centre seat.
    if n == 1 { return (0., r); }
    if n == 2 { return (if i == 0 { 0.96*r } else { -0.96*r }, 0.28*r); }
    let a = TAU * ((i as f32 + 0.5) / n as f32 - 0.25);
    let (dy, dx) = a.sin_cos();
    // Separate rows enough for the request bubble and the two captions.
    let y = match n {
        4 => 0.81 * dy.signum(),
        8 => dy.signum() * if dy.abs() > 0.7 { 0.91 } else { 0.44 },
        _ => dy,
    };
    let x = if y == dy { dx } else { dx.signum() * (1. - y*y).sqrt() };
    (r * x, r * y)
}

#[::core::prelude::v1::test]
fn crowded_labels_clear_neighbouring_avatars() {
    for n in 2..=8 {
        for r in [115., 117., 155.] {
            for i in 0..n {
                let (dx,dy) = node(i,n,r);
                let half = caption_width(dx,dy,394.,n,r) / 2.;
                for j in 0..n {
                    if i == j { continue; }
                    let (x,y) = node(j,n,r);
                    let gap_x = ((x-dx).abs()-half).max(0.);
                    let gap_y = (dy+29.-y).max(y-dy-65.).max(0.);
                    assert!(gap_x.hypot(gap_y) >= 28.9, "n={n}, i={i}, j={j}");
                }
            }
        }
    }
}

// One canvas: never independently round the two arcs and the central dot.
pub(super) fn mark(x: f32, y: f32, c: u32) -> Div {
    at(x - 10., y - 10., 20., 20.).child(
        canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                let mid = b.center();
                let k = 17. / 20.;
                let pos = |r: f32, a: f32| mid + point(px(k * r * a.cos()), px(k * r * a.sin()));
                let dot = |pt: Point<Pixels>, r: f32, w: &mut Window| {
                    let mut path = PathBuilder::fill();
                    for i in 0..32 {
                        let a = TAU * i as f32 / 32.;
                        let v = pt + point(px(r * k * a.cos()), px(r * k * a.sin()));
                        if i == 0 {
                            path.move_to(v)
                        } else {
                            path.line_to(v)
                        }
                    }
                    path.close();
                    if let Ok(shape) = path.build() {
                        w.paint_path(shape, rgb(c))
                    }
                };
                for r in [8.2, 5.4] {
                    let mut path = PathBuilder::stroke(px(1.6 * k));
                    for i in 0..=80 {
                        let v = pos(r, TAU * (1. / 3. + i as f32 / 96.));
                        if i == 0 {
                            path.move_to(v)
                        } else {
                            path.line_to(v)
                        }
                    }
                    if let Ok(shape) = path.build() {
                        w.paint_path(shape, rgb(c))
                    }
                    for a in [TAU / 3., TAU / 6.] {
                        dot(pos(r, a), 0.8, w)
                    }
                }
                dot(mid, 2.4, w)
            },
        )
        .size_full(),
    )
}
/// The title-bar mark: the theme's picture, the cat, or the radar.
pub(super) fn brand(x: f32, y: f32) -> Div {
    parts::brand_art(x, y, 22.)
        .or_else(|| parts::brand_is_cat().then(|| about::cat_mark(x, y, 22.)))
        .unwrap_or_else(|| mark(x, y, TEAL))
}
pub(super) fn arc(x: f32, y: f32, r: f32, p: f32) -> Div {
    ring(x, y, r, p, 0.)
}
pub(super) fn ring(x: f32, y: f32, r: f32, p: f32, seconds: f32) -> Div {
    let (share, turn) = if p <= 0. {
        (0.22, seconds / 1.2)
    } else {
        (p.clamp(0.001, 1.), 0.)
    };
    if parts::radar_look().line == parts::Line::Pixel {
        return at(x - r, y - r, 2. * r, 2. * r).child(canvas(|_, _, _| (), move |b, _, win, _| {
            let place = move |i: usize| {
                let a = TAU * (i as f32 / 240. + turn - 0.25);
                (r * a.cos(), r * a.sin())
            };
            squares(win, b.center(), 3., rgb(EDGE), (0..240).map(place));
            squares(win, b.center(), 3., rgb(TEAL), (0..=(240. * share) as usize).map(place));
        }).size_full());
    }
    at(x - r, y - r, 2. * r, 2. * r)
        .child(
            at(-1.5, -1.5, 2. * r + 3., 2. * r + 3.)
                .rounded_full()
                .border(px(3.))
                .border_color(rgb(EDGE)),
        )
        .child(stroke(r, r, r, share, turn - 0.25, 3.)
            .when(p > 0. && seconds > 0., |arc| arc.opacity(1. - 0.08 * motion::breath(seconds))))
}

// The arc ends and the hub halo share subpixel coordinates with their path.
// Independent Divs snap to different pixels on fractional Windows scales.
fn paint_disc(win: &mut Window, center: Point<Pixels>, radius: f32, alpha: f32) {
    let mut path = PathBuilder::fill();
    let steps = if radius > 8. { 120 } else { 20 };
    for i in 0..steps {
        let (dy, dx) = (TAU * i as f32 / steps as f32).sin_cos();
        let point = center + point(px(radius * dx), px(radius * dy));
        if i == 0 { path.move_to(point); } else { path.line_to(point); }
    }
    path.close();
    if let Ok(shape) = path.build() {
        let mut color = rgb(TEAL);
        color.a *= alpha;
        win.paint_path(shape, color);
    }
}

pub(super) fn stroke(x: f32, y: f32, r: f32, p: f32, offset: f32, thickness: f32) -> Div {
    at(x - r, y - r, 2. * r, 2. * r).child(
        canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                let mut path = PathBuilder::stroke(px(thickness));
                for i in 0..=96 {
                    let a = TAU * (p * i as f32 / 96. + offset);
                    let v = b.center() + point(px(r * a.cos()), px(r * a.sin()));
                    if i == 0 {
                        path.move_to(v)
                    } else {
                        path.line_to(v)
                    }
                }
                for end in [offset, offset + p] {
                    let (dy, dx) = (TAU * end).sin_cos();
                    paint_disc(w, b.center() + point(px(r * dx), px(r * dy)), thickness * 0.5, 1.);
                }
                if let Ok(shape) = path.build() {
                    w.paint_path(shape, rgb(TEAL))
                }
            },
        )
        .size_full(),
    )
}
fn dashed(x: f32, y: f32, r: f32, turn: f32, spinner: bool) -> Div {
    let (thickness, dash, color) = if spinner {
        (2.5, 6., TEAL)
    } else {
        (1., 4., EDGE)
    };
    at(x - r, y - r, r * 2., r * 2.).child(
        canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                let mut path = PathBuilder::stroke(px(thickness));
                let length = TAU * r;
                let mut start = 0.;
                while start < length {
                    for i in 0..=3 {
                        let a = TAU * turn + (start + dash * i as f32 / 3.).min(length) / r;
                        let v = b.origin + point(px(r + r * a.cos()), px(r + r * a.sin()));
                        if i == 0 {
                            path.move_to(v)
                        } else {
                            path.line_to(v)
                        }
                    }
                    start += dash * 2.;
                }
                if let Ok(shape) = path.build() {
                    w.paint_path(shape, rgb(color))
                }
            },
        )
        .size_full(),
    )
}
pub(super) fn pointer(x: f32, base: f32, below: bool, side: bool) -> Div {
    at(x - 7., base - 7., 14., 14.).child(
        canvas(
            |_, _, _| (),
            move |b, _, win, _| {
                let sign = if below != (side && rtl()) { 1. } else { -1. };
                for fill in [true, false] {
                    let mut path = if fill {
                        PathBuilder::fill()
                    } else {
                        PathBuilder::stroke(px(1.))
                    };
                    let at = |x: f32, y: f32| {
                        let tip = px(7. + sign * y);
                        b.origin + if side { point(tip, px(x)) } else { point(px(x), tip) }
                    };
                    path.move_to(at(0., -1.));
                    path.line_to(at(7., 6.));
                    path.line_to(at(14., -1.));
                    if fill {
                        path.close()
                    }
                    if let Ok(p) = path.build() {
                        win.paint_path(p, rgb(if fill { BG } else { 0x45958f }))
                    }
                }
            },
        )
        .size_full(),
    )
}
impl Ui {
    // Snapshot fixtures use exactly the same renderer as live protocol events.
    pub fn fixture(&mut self, response: usize) {
        use serde_json::json;
        let first = self.state.version == 0;
        self.response = response;
        self.state.stored = (response == 3).then(Instant::now);
        self.start = Instant::now();
        if first {
            // App.Snapshots.cs stages the same two sample files in every window.
            self.state.files = vec![
                r"C:\Users\me\Pictures\IMG_2048.HEIC".into(),
                r"C:\Users\me\Documents\Plan.pdf".into(),
            ];
        }
        self.state.version = 1;
        self.state.online = !self.offline;
        self.state.devices = if self.offline {
            Vec::new()
        } else {
            vec![
                json!({"id":"phone","name":"iPhone","deviceKind":"phone","state":if response==3{"sent"}else{""},"status":match response{2=>L::t("req.declined"),3=>L::t("req.received"),_=>String::new()},"ask":if response<2{json!({"id":"demo","wants":L::f("ask.wants",&[&L::f("what.photos",&[&3])]),"receiving":response==1,"progress":0.6,"status":format!("{} · 46.2 MB/s",L::f("req.receivingPct",&[&0.6]))})}else{serde_json::Value::Null}}),
                json!({"id":"mac","name":"MacBook Air","deviceKind":"laptop","busy":true,"progress":0.42,"status":format!("{} · 48.5 MB/s",L::f("send.sending",&[&0.42]))}),
                json!({"id":"pad","name":"iPad Pro","deviceKind":"tablet","state":"sent","status":L::t("send.sent")}),
                json!({"id":"pro","name":"iPhone 15 Pro Max","state":"declined","status":L::t("send.declined")}),
            ]
        };
        motion::sync(&mut self.tracks, &self.state.devices)
    }
    fn stage(&mut self, width: f32, h: f32, win: &Window, cx: &mut Context<Self>) -> Div {
        let mut d = div().relative().w(px(width)).h(px(h));
        let empty = self.state.devices.is_empty();
        let hint = if self.page == Main {
            self.main_hint()
        } else if empty {
            self.airdrop_hint()
        } else {
            None
        };
        let (x, y) = (width * 0.5, hub_y(h));
        let r = orbit(width, h);

        let now = Instant::now();
        let mode = if self.mode == 0 && self.state.devices.len() > 8 {
            1
        } else {
            self.mode
        };
        let radio = self.state.wifi["radio"].as_str();
        let air = !self.offline && self.options.first() != Some(&false);
        // Other active transports also discover devices when AirDrop is unavailable.
        let ready = !self.offline && (self.demo || self.state.protocols.iter().any(|v| {
            if v == "airdrop" {
                air && matches!(radio, None | Some("on" | "ready"))
            } else {
                true
            }
        }));
        let standby = air
            && !self.demo
            && (radio == Some("standby")
                || (radio == Some("off") && self.state.wifi["mode"] == "ondemand"));
        let starting = air && !self.demo && radio == Some("starting");
        let transferring = self.state.devices.iter().any(nearby::transferring);
        let listening = ready && self.state.online && win.is_window_active() && hint.is_none();
        let animate = (listening || transferring) && mode == 0 && !self.still && {
            use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
            let hwnd = placement::handle(win) as _;
            unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 }
        };
        let (fade, clock) = self.scene.sample(now, mode, animate, self.still);
        if fade < 1. {
            d = d.top(px(8. * (1. - fade))).opacity(fade);
            win.request_animation_frame();
        }
        let look = parts::radar_look();
        if mode == 0 {
            d = d.children(parts::radar_art(width, h));
            // Use GPUI's frame callback, not an independent 28/36 ms timer.
            if animate { win.request_animation_frame(); }
            let labels = self.radar_captions(width, r, cx);
            let breath = clock.filter(|_| look.pulse && (ready || transferring))
                .map(|t| motion::hub_breath(t, skin::style().dark));
            d = d.children(ground(x, y, r, look));
            for radius in ring_radii(r, look.count) {
                if standby && !ready {
                    d = d.child(dashed(x, y, radius, 0., false));
                    continue;
                }
                d = d.child(if look == parts::Radar::default() {
                    guide(x, y, radius, 1., EDGE, &labels).opacity(0.85)
                } else {
                    styled_guide(x, y, radius, look, &labels).opacity(look.alpha)
                });
            }
            let age = self
                .state
                .stored
                .map_or(3., |t| now.duration_since(t).as_secs_f32());
            let done = age < 3.;
            let t = if self.still { 3. } else { age };
            // Keep the hub, glyph and stroke aligned to the same pixels.
            // Completion feedback is separate from the stationary border.
            let color = if done { GREEN } else { TEAL };
            let glyph = if done {
                "\u{e73e}"
            } else if self.hub == 2 || (self.hub == 0 && crate::quick::has_battery()) {
                "\u{e7f8}"
            } else {
                "\u{e7f4}"
            };
            if t < 0.7 {
                win.request_animation_frame();
            }
            if done && self.scene.deadline != self.state.stored {
                self.scene.deadline = self.state.stored;
                let remaining = std::time::Duration::from_secs(3)
                    .saturating_sub(now.duration_since(self.state.stored.unwrap()));
                cx.spawn(async move |weak, cx| {
                    cx.background_executor().timer(remaining).await;
                    let _ = weak.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
            if let Some(frame) = breath {
                // A fixed canvas keeps fractional radii out of pixel-rounded layout.
                d = d.child(at(x - 51., y - 51., 102., 102.).child(
                    canvas(|_, _, _| (), move |b, _, w, _| {
                        paint_disc(w, b.center(), frame.radius, frame.alpha);
                    }).size_full()
                ));
            }
            let picture = parts::hub_art(if done {
                "done"
            } else if transferring {
                "transferring"
            } else if empty {
                "empty"
            } else {
                "idle"
            });
            if picture.is_none() || look.hub_disc {
                d = d.child(parts::badge(
                    Part::Hub, x, y, 29.,
                    if done { 0xdff6dd } else { TINT },
                    if done { 2.5 } else { 1.5 },
                    TEAL,
                    done.then_some(GREEN),
                ));
            }
            d = d
                .child(if let Some(art) = picture {
                    art.centred(x, y, look.hub_size)
                } else {
                    icon(
                        x,
                        y,
                        glyph,
                        20. * (0.5 + 0.5 * motion::ease(t / 0.32)),
                        color,
                    )
                    .opacity((t / 0.2).min(1.))
                })
                .when(!empty, |d| d.child(center(x, y + 46., 100., L::t("radar.thisPc"), 11., SUB)));
            if starting {
                let turn = if self.still || !win.is_window_active() {
                    0.
                } else {
                    win.request_animation_frame();
                    (self.start.elapsed().as_secs_f32() / 1.6).fract()
                };
                d = d.child(dashed(x, y, 29., turn, true));
            }
            if t < 0.7 {
                d = d.child(wave(x, y, 29., t));
            }
        }
        let mut d = if hint.is_some() { d } else {
            self.nearby(d, width, h, r, win, cx)
        };
        if let Some((title, detail, color)) = hint {
            // No device rows: replace the empty-state copy below the ring.
            d = d.child(strong(center(
                    width / 2.,
                    h - 42.,
                    width - 24.,
                    title,
                    13.,
                    color,
                )));
            if !detail.is_empty() {
                d = d.child(
                    at(20., h - 30., width - 40., 30.)
                        .overflow_hidden()
                        .text_size(px(11.))
                        .line_height(px(15.))
                        .text_color(rgb(SUB))
                        .text_center()
                        .child(detail),
                );
            }
        }
        d
    }
    pub(super) fn channels_closed(&self) -> bool {
        self.offline
            || (!self.demo
                && !self.options.is_empty()
                && self.options.iter().take(6).all(|on| !*on)
                && self.options.get(preferences::MTA_V1_OPTION) != Some(&true))
    }
    fn airdrop_hint(&self) -> Option<(String, String, u32)> {
        self.state.airdrop_issue.map(|issue| (L::t("pill.airPaused"), L::t(issue), RED))
    }
    /// Main-window status hint derived purely from what the snapshot already
    /// carries. Mirrors App.Events.cs (state -> air), RadarView.xaml.cs
    /// Hint/ShowBlocked, and the receiving / done hub states.
    fn main_hint(&self) -> Option<(String, String, u32)> {
        use windrop_core::l10n::L;
        if self.offline {
            return None;
        }
        let peers = &self.state.devices;
        // A transfer has its own ring and status on the peer. A second
        // banner would cover the top row and repeat the percentage.
        if !peers.is_empty() {
            return None;
        }
        if let Some(stored) = self.state.stored {
            let done = self.still || stored.elapsed().as_secs_f32() < 3.;
            if done {
                let text = if !self.folder.is_empty() {
                    L::f("done.savedTo", &[&self.folder])
                } else {
                    String::new()
                };
                if !text.is_empty() {
                    return Some((text, String::new(), GREEN));
                }
            }
        }
        if self.demo || self.live.is_none() {
            return None;
        }
        let wifi = &self.state.wifi;
        if wifi["lanOnly"] == true {
            return Some((L::t("lan.noAir"), L::t("lan.hint"), SUB));
        }
        let radio = wifi["radio"].as_str();
        if self.channels_closed() {
            return Some((L::t("status.off"), L::t("radar.offHint"), SUB));
        }
        if radio == Some("service_stopped") || (wifi.is_null() && self.state.version > 0) {
            return Some((L::t("status.noService"), L::t("radar.serviceHint"), RED));
        }
        if radio == Some("error") {
            let detail = wifi["detail"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| self.state.error.clone());
            let detail = match (detail.as_str(), L::code()) {
                ("DMA memory is fragmented. Restart Windows and try again.", "zh") =>
                    "低地址内存碎片过多，无法分配 DMA 缓冲区。请重启 Windows 后重试。".to_owned(),
                ("DMA memory is fragmented. Restart Windows and try again.", "zh-Hant") =>
                    "低位址記憶體碎片過多，無法分配 DMA 緩衝區。請重新啟動 Windows 後再試。".to_owned(),
                ("DMA memory is fragmented. Restart Windows and try again.", "ar") =>
                    "ذاكرة DMA مجزأة. أعد تشغيل Windows وحاول مرة أخرى.".to_owned(),
                ("DMA memory is fragmented. Restart Windows and try again.", "th") =>
                    "หน่วยความจำ DMA กระจัดกระจาย ให้รีสตาร์ต Windows แล้วลองอีกครั้ง".to_owned(),
                _ => detail,
            };
            return Some((L::t("status.error"), detail, RED));
        }
        if let Some(hint) = self.airdrop_hint() {
            return Some(hint);
        }
        if self.state.version == 0 {
            return Some((L::t("status.starting"), String::new(), INK));
        }
        let mode = wifi["effectiveMode"]
            .as_str()
            .or_else(|| wifi["mode"].as_str())
            .unwrap_or("");
        if wifi["card"].as_str() == Some("") && mode != "off" {
            return Some((L::t("radar.noCard"), L::t("radar.noCardHint"), INK));
        }
        if radio == Some("starting") {
            return Some((L::t("status.starting"), String::new(), INK));
        }
        if !matches!(radio, Some("on" | "ready")) {
            if mode == "off" {
                return Some((L::t("status.off"), L::t("radar.offHint"), SUB));
            }
            return Some((L::t("status.standby"), L::t("radar.standby"), SUB));
        }
        None
    }
    // RadarView.OnHostPreviewKeyDown: Esc drops an armed cancel without cancelling the transfer.
    // SendWindow.xaml:72 IsCancel makes Esc close the Send window (only once nothing is armed).
    // Ctrl+V stages the clipboard like 粘贴.
    fn radar_keys(&mut self, e: &KeyDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        if self.links_ui.open(){
            if key=="escape"{self.links_ui.close();cx.stop_propagation();cx.notify()}
            return;
        }
        if key == "v" && e.keystroke.modifiers.control {
            self.stage_clipboard()
        } else if key == "escape" {
            if self.state.devices.iter().any(|p| p["confirmCancel"] == true) {
                self.dispatch(live::Action::Transfer(
                    "disarm_all_cancels",
                    serde_json::Value::Null,
                ))
            } else if self.page == Send {
                win.remove_window();
                cx.stop_propagation();
                return;
            } else {
                return;
            }
        } else {
            return;
        }
        cx.stop_propagation()
    }
    pub(super) fn main_view(
        &mut self,
        mut root: Div,
        width: f32,
        height: f32,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        // With no focused element the dispatch root is the window root, which is this div.
        root = root.on_key_down(cx.listener(Self::radar_keys));
        let send = self.page == Send;
        let layout = if send {
            skin::Layout::default()
        } else {
            skin::layout()
        };
        let (top_inset, bottom_inset) = if send {
            (40., 0.)
        } else {
            self.nav_vertical_insets(cx)
        };
        let top = if send {
            100.
        } else if self.banner || self.state.download.is_some() {
            top_inset + 45.
        } else {
            top_inset
        };
        if self.live.is_some() {
            root =
                root.child(at(0., 0., width, height).id("drop").on_drop(
                    cx.listener(|s, e: &ExternalPaths, _, _| s.stage_files(Self::paths(e))),
                ))
        }
        let mut send_extra = 0.;
        if send {
            use windrop_core::l10n::L;
            use std::path::Path;
            let files: Vec<(String, String)> = self
                .state
                .files
                .iter()
                .map(|p| {
                    let name = Path::new(p)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    (name, p.clone())
                })
                .collect();
            let total = files.len();
            // Two rows keep the radar, peers and footer clear in the 440x650 window.
            const MAX_ROWS: usize = 2;
            let shown = total.min(MAX_ROWS);
            let extra = if shown == 0 {
                0.
            } else {
                20. * shown as f32 - 6.
            };
            send_extra = extra;
            let hy = if shown == 0 { 77. } else { 72. };
            // Right-aligned to the remove buttons below; the labels set the widths.
            let link = |text: &str| pages::measure_text(cx, text, 12., FontWeight::NORMAL).ceil() + 2.;
            let (paste, clear) = (L::t("main.paste"), L::t("main.clear"));
            let (paste_w, clear_w) = (link(&paste), link(&clear));
            let clear_x = 412. - clear_w;
            let paste_x = clear_x - 16. - paste_w;
            let title_max = paste_x - 53. - 78.;
            let title = if shown == 0 {
                wireless::fit(win, &self.payload(), title_max, 13., FontWeight::SEMIBOLD)
            } else {
                L::t("main.files")
            };
            let title_w = pages::measure_text(cx, &title, 13., FontWeight::SEMIBOLD).ceil().min(title_max) + 2.;
            let count_x = 53. + title_w + 8.;
            root = root
                .child(panel(16., 54., 408., 46. + extra, 8., CARD))
                .child(icon(36., hy, "\u{e7c3}", 14., TEAL))
                .child(strong(txt(
                    53.,
                    hy,
                    title_w,
                    title,
                    13.,
                    INK,
                )))
                .child(
                    at(count_x, hy - 9.5, 22., 19.)
                        .rounded_full()
                        .bg(rgb(TINT))
                        .child(center(11., 9., 22., total.to_string(), 11., TEAL)),
                )
                .child(click(
                    txt(paste_x, hy, paste_w, paste, 12., SUB),
                    905,
                    cx,
                    |s, _, _| s.stage_clipboard(),
                ))
                .child(click(
                    txt(clear_x, hy, clear_w, clear, 12., SUB),
                    906,
                    cx,
                    |s, _, _| s.dispatch(live::Action::Clear),
                ));
            if total > shown {
                root = root.child(txt(
                    count_x + 28.,
                    hy,
                    40.,
                    format!("+{}", total - shown),
                    11.,
                    SUB,
                ));
            }
            for (i, (name, path)) in files.into_iter().take(shown).enumerate() {
                let cy = 96. + 20. * i as f32;
                let fit = wireless::fit(win, &name, 354., 12., FontWeight::NORMAL);
                let file = path.clone();
                root = root
                    .child(txt(30., cy, 356., fit, 12., INK))
                    .child(click(
                        at(397., cy - 10., 20., 20.)
                            .child(icon(10., 10., "\u{e711}", 9., SUB)),
                        990 + i,
                        cx,
                        move |s, _, _| {
                            if s.demo {
                                s.state.files.retain(|p| p != &file);
                            } else {
                                s.dispatch(live::Action::Unstage(file.clone()));
                            }
                        },
                    ));
            }
        } else {
            if let Some(download) = &self.state.download {
                root = root
                    .child(at(0., top_inset, width, 45.).bg(rgb(TINT)))
                    .child(about::download_logo(14., top_inset + 8., 29., download, self.still, win))
                    .child(txt(54., top_inset + 22., width - 66., self.state.update_status.clone(), 12., INK));
            } else if self.banner {
                root = root
                    .child(at(0., top_inset, width, 45.).bg(rgb(TINT)))
                    .child(strong(txt(
                        16.,
                        top_inset + 22.,
                        width - 236.,
                        L::f(if self.state.update_preview { "update.barPreview" } else { "update.bar" },
                            &[&self.state.update_tag.as_deref().unwrap_or("v0.1.40").trim_start_matches('v')]),
                        12.,
                        INK,
                    )))
                    .child(click(
                        button(width-208., top_inset + 8., 102., 28., L::t("update.now"), true),
                        71008,
                        cx,
                        |s, _, _| {
                            if let Some(tag) = s.state.update_tag.clone() {
                                s.dispatch(live::Action::Update(Some(tag)))
                            } else {
                                s.banner = false;
                            }
                        },
                    ))
                    .child(click(
                        button(width-100., top_inset + 8., 84., 28., L::t("update.later"), false),
                        5,
                        cx,
                        |s, _, _| {
                            if let Some(tag) = s.state.update_tag.clone() {
                                s.dispatch(live::Action::Skip(tag))
                            }
                            s.banner = false
                        },
                    ))
            }
        }
        let banner=send && !self.state.default_dispatch.is_null();
        let n=self.state.devices.len();
        let tiles=n>0 && (self.mode!=0 || n>8);
        let side=if send{16.}else{12.};
        let h=if send{
            (if banner{376.}else{430.})-send_extra
        }else{
            let target = if self.mode == 0 && n <= 8 {
                radar_height(height - bottom_inset - top - 10.)
            } else {
                stage_height_for(self.mode, n, width - 2. * side, layout)
            };
            motion::slide(win,cx,"stage-height",target,self.still).round()
        };
        let (root, top) = if send {
            (root, top)
        } else {
            self.plugin_bars(root, top, height - bottom_inset, width, cx)
        };
        let (mut root,top)=if !send && self.state.race["dir"].is_number(){
            let name=race::protocol_name(self.state.race["protocol"].as_str().unwrap_or(""));
            let caption=format!("竞速 · {name} · {}",if self.state.race["busy"].is_string(){"正在校验"}else if self.state.race["dir"]==0{"发送 1 GB"}else{"等待接收 1 GB"});
            let qr=self.state.race["protocol"]=="xiaomi" && self.state.race["dir"]==1 && !self.state.race["busy"].is_string();
            let mut banner=panel(12.,top,width-24.,40.,8.,TINT)
                .child(txt(14.,20.,width - if qr {234.} else {128.},caption.to_owned(),12.,TEAL))
                .child(click(button(width-102.,6.,66.,28.,"取消",false),91901,cx,|s,_,_|s.dispatch(live::Action::Race(serde_json::json!({"op":"cancel"})))));
            if qr {
                banner=banner.child(click(button(width-210.,6.,100.,28.,"显示二维码",true),91902,cx,
                    |ui,_,cx| crate::xiaomi_share::open(ui,cx)));
            }
            (root.child(banner),top+44.)
        }else{(root,top)};
        let mut chips = div();
        let stage_top=if send{56.}else{54.};
        let mut x=24.;
        let mut chip_y=0.;
        if !send {
            for (i, path) in self.state.files.iter().enumerate() {
                let name = std::path::Path::new(path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let size = (name
                    .chars()
                    .map(|c| if c.is_ascii() { 7. } else { 12. })
                    .sum::<f32>()
                    + 38.)
                    .clamp(62., 160.);
                if x + size > width - 66. {
                    x = 24.;
                    chip_y += 32.
                }
                let file = path.clone();
                chips = chips.child(
                    panel(x, chip_y, size, 24., 6., BG)
                        .child(txt(
                            6.,
                            11.,
                            size - 32.,
                            wireless::fit(win, &name, size - 32., 11., FontWeight::NORMAL),
                            11.,
                            INK,
                        ))
                        .child(click(
                            at(size - 23., 1., 20., 20.).child(icon(10., 10., "\u{e711}", 9., SUB)),
                            71200 + i,
                            cx,
                            move |s, _, _| s.dispatch(live::Action::Unstage(file.clone())),
                        ).aria_label(format!("{} · {}", L::t("set.remove"),name))),
                );
                x += 6. + size;
            }
        }
        let extra = if self.state.files.is_empty() || send {
            0.
        } else {
            chip_y + 32.
        };
        let tray_extra=extra;
        let extra=motion::slide(win,cx,"tray-height",extra,self.still).round();
        let recent_count = self.records.iter().filter(|r| r.sent == (self.tab == 1)).take(3).count();
        let nearby_h = stage_top + h;
        let files_h = 60. + extra;
        let recent_h = 44. + recent_count.max(1) as f32 * 56.;
        let (nearby_y, files_y, recent_top, full) = if send {
            (0., nearby_h + 12., nearby_h + 12. + files_h + 12., 499.)
        } else {
            let (nearby_y, files_y, recent_top, end) =
                main_section_offsets(layout.sections, nearby_h, files_h, recent_h, layout.section_gap());
            (nearby_y, files_y, recent_top, main_content_height(layout.sections, end))
        };
        let rows_y = recent_top + 44.;
        let room=if tiles {parts::card_trim()} else {0.};
        let stage=if tiles {at(side-room,stage_top-room,width-2.*side+2.*room,h+2.*room).p(px(room)).overflow_hidden()}
            else {panel(side,stage_top,width-2.*side,h,12.,PANEL).overflow_hidden()};
        let inset=if tiles{0.}else{2.};
        let stage=stage.child(self.stage(width-2.*side-inset,h-inset,win,cx));
        let recent:Vec<_>=self.records.iter().filter(|r|r.sent==(self.tab==1)).take(3).collect();
        let mut nearby_block = at(0., nearby_y, width, nearby_h)
            .child(at(side,0.,180.,stage_top).flex().when(rtl(), |d| d.flex_row_reverse()).items_center().gap(px(7.))
                .child(label(L::t("main.nearby"),14.,INK).font_weight(FontWeight::MEDIUM))
                .when(n>0,|v|v.child(numeric(label(n.to_string(),12.,SUB)))));
        let views: &[usize] = if self.demo || self.live.is_none() {
            &[0, 1, 2]
        } else {
            &self.state.views
        };
        let titles = ["view.radar","view.list","view.grid"].map(L::t);
        let measure = |t:&str| pages::measure_text(cx,t,12.,FontWeight::MEDIUM).ceil();
        let needed = views.iter().map(|&i| measure(&titles[i])+30.).fold(56.,f32::max);
        let tabs = ["main.received","main.sent"].map(L::t);
        let tab_w = tabs.iter().map(|s| measure(s)+18.).fold(68.,f32::max);
        let paste_w = (measure(&L::t("main.paste"))+16.).max(52.);
        let add_w = (measure(&L::t("main.addShort"))+16.).max(84.);
        let add_x = width - 32. - paste_w - add_w;
        let copy_w = (add_x - 76.).max(1.);
        let clear_w = (measure(&L::t("main.clear"))+5.).max(40.);
        let icons_only = 2.*side + measure(&L::t("main.nearby"))*1.2 + 48. + needed*views.len() as f32 > width;
        let slot_w = if icons_only {34.} else {needed};
        let strip_width = 8. + slot_w * views.len() as f32;
        let strip_x = width - side - strip_width;
        if views.len() > 1 {
            let slot=views.iter().position(|&v|v==self.mode).unwrap_or(0);
            let x=motion::slide(win,cx,"view-selection",slot_w*slot as f32,self.still);
            nearby_block=nearby_block.child(panel(strip_x,stage_top/2.-15.,strip_width,30.,8.,CARD))
                .child(at(strip_x+4.+x,stage_top/2.-12.,slot_w,24.).shape(Part::Chip, 6.).bg(rgb(TINT)));
        }
        for (i, (glyph, title)) in [
            ("\u{eb44}", titles[0].clone()),
            ("\u{e8fd}", titles[1].clone()),
            ("\u{f0e2}", titles[2].clone()),
        ]
        .into_iter()
        .enumerate()
        {
            let Some(slot) = views.iter().position(|&v| v == i) else { continue };
            if views.len() < 2 { continue; }
            let c = if i == self.mode { TEAL } else { SUB };
            nearby_block = nearby_block.child(click(
                at(strip_x + 4. + slot_w * slot as f32, stage_top/2.-12., slot_w, 24.)
                    .shape(Part::Chip, 6.)
                    .when(i == self.mode, |s| {
                        s.font_weight(FontWeight::MEDIUM)
                    })
                    .child(icon(if icons_only {17.} else {14.}, 12., glyph, 12., c))
                    .when(!icons_only, |d| d.child(txt(23., 12., slot_w-24., title, 12., c))),
                10 + i,
                cx,
                move |s, _, _| {
                    s.mode = i;
                    s.dispatch(live::Action::Settings(
                        serde_json::json!({"DeviceView":(windrop_core::modules::Modules::VIEWS[i])}),
                    ));
                },
            ))
        }
        nearby_block=nearby_block.child(stage);
        let mut body = div()
            .relative()
            .w(px(width))
            .h(px(if send { 499. } else { full }))
            .flex_shrink_0()
            .child(nearby_block);
        if send {
            use windrop_core::l10n::L;
            let mut top=top+send_extra;
            if banner{
                let a=&self.state.default_dispatch;
                let names=|key:&str|a[key].as_array().into_iter().flatten().filter_map(|n|n.as_str()).collect::<Vec<_>>().join(&L::t("what.join"));
                let count=a["pendingCount"].as_u64().unwrap_or_default();
                let sec=a["seconds"].as_u64().unwrap_or_default();
                let sent=a["dispatchedCount"].as_u64().unwrap_or_default();
                let waiting=a["phase"]=="waiting";
                let message=if waiting && sent>0{L::f("def.waitingPartial",&[&sent,&count,&sec,&names("pendingNames")])}
                    else if waiting{L::f("def.waiting",&[&count,&sec,&names("pendingNames")])}
                    else if a["phase"]=="timeout"{L::f("def.timeout",&[&names("pendingNames")])}
                    else{names("reasons")};
                let message = if (waiting || a["phase"] == "timeout") && !names("reasons").is_empty() {
                    format!("{} · {}", names("reasons"), message)
                } else { message };
                root=root.child(panel(16.,top+8.,408.,46.,8.,TINT))
                    .child(icon(34.,top+31.,if waiting{"\u{e735}"}else{"\u{e7ba}"},13.,TEAL))
                    .child(at(48.,top+15.,282.,32.).overflow_hidden().text_size(px(11.)).line_height(px(16.)).text_color(rgb(INK)).child(message))
                    .child(click(txt(346.,top+31.,73.,L::t(if waiting{"def.stopWait"}else{"def.dismiss"}),12.,TEAL),98201,cx,
                        |s,_,_|s.dispatch(live::Action::Transfer("dismiss_default_dispatch",serde_json::Value::Null))));
                top+=54.;
            }
            return root
                .child(at(0., top, width, height - 51. - top).child(body))
                .child(at(0., height - 51., 440., 51.).bg(rgb(CARD)))
                .child(txt(
                    16.,
                    height - 25.,
                    250.,
                    if self.demo{format!("{} · Win+Shift+D",L::t("send.hint"))}else if self.state.hotkey.is_empty(){L::t("send.hint")}else{format!("{} · {}",L::t("send.hint"),self.state.hotkey)},
                    12.,
                    SUB,
                ))
                .child(click(
                    button(224., height - 40., 125., 30., L::t("send.more"), false),
                    13,
                    cx,
                    |s, _, cx| s.open(Main, cx),
                ))
                .child(click(
                    button(355., height - 40., 69., 30., L::t("send.close"), false),
                    14,
                    cx,
                    |_, w, _| w.remove_window(),
                ));
        }
        body = body
            .child(
                panel(side, files_y, width-2.*side, 60.+extra, 10., CARD)
                    .id("stage-drop")
                    .drag_over::<ExternalPaths>(|s,_,_,_|s.bg(rgb(TINT)).border_color(rgb(TEAL)))
                    .on_drop(cx.listener(|s, e: &ExternalPaths, _, cx| {
                        cx.stop_propagation();
                        s.stage_files(Self::paths(e))
                    }))
                    .when(self.state.files.is_empty(), |d|d.border_dashed().border_color(rgb(0xd1d1d1))),
            )
            .child(parts::halo(Part::Avatar,40.,files_y+30.,16.,TINT))
            .child(icon(40.,files_y+30.,if self.state.files.is_empty(){"\u{e896}"}else{"\u{e7c3}"},15.,TEAL))
            .child(txt(68.,files_y+20.,copy_w,
                if self.state.files.is_empty() {L::t("main.dropTitle")}else{
                    wireless::fit(win,&self.payload(),copy_w,13.,FontWeight::MEDIUM)
                },13.,INK).font_weight(FontWeight::MEDIUM))
            .when(self.state.files.is_empty(), |e| {
                e.child(txt(68.,files_y+40.,copy_w,L::t("main.dropTarget"),12.,SUB))
            })
            .when(!self.state.files.is_empty(), |e| {
                e.child(txt(68.,files_y+40.,(copy_w-clear_w-4.).max(1.),L::t("main.pickTarget"),12.,SUB))
                    .child(click(
                        txt(add_x-8.-clear_w,files_y+40.,clear_w,L::t("main.clear"),12.,TEAL),
                        908,
                        cx,
                        |s, _, _| s.dispatch(live::Action::Clear),
                    ))
            })
            .child(click(
                button(add_x, files_y+14., add_w, 32., L::t("main.addShort"), false),
                15,
                cx,
                |s, _, cx| {
                    if s.demo {
                        s.open(Send, cx)
                    } else {
                        s.pick(None)
                    }
                },
            ))
            .child(click(
                button(width-24.-paste_w, files_y+14., paste_w, 32., L::t("main.paste"), false),
                907,
                cx,
                |s, _, _| s.stage_clipboard(),
            ))
            .when(extra > 0., |v| {
                v.child(
                    at(0., files_y + 56., width, extra)
                        .child(chips.opacity(if tray_extra > 0. { (extra / tray_extra).min(1.) } else { 1. })),
                )
            })
            .when(tray_extra > 0. && extra>=tray_extra, |v| {
                v.child(txt(
                    width - 62.,
                    files_y + 56. + chip_y + 12.,
                    44.,
                    L::f("main.count", &[&self.state.files.len()]),
                    11.,
                    SUB,
                ))
            })
            .child(panel(side, recent_top, 8.+tab_w*2., 32., 8., CARD))
            .child(click(
                txt(width-140.,recent_top+16.,128.,L::t("main.allHistory"),12.,TEAL).justify_end(),
                16,
                cx,
                |s, w, cx| s.navigate(Some(navigation::HISTORY), w, cx),
            ));
        let x=motion::slide(win,cx,"recent-selection",tab_w*self.tab as f32,self.still);
        body=body.child(at(16.+x,recent_top+4.,tab_w,24.).shape(Part::Chip, 6.).bg(rgb(TINT)));
        for (i, t) in tabs.into_iter().enumerate() {
            body = body.child(click(
                at(16. + i as f32 * tab_w, recent_top+4., tab_w, 24.)
                    .shape(Part::Chip, 6.)
                    .when(self.tab == i, |s| {
                        s.font_weight(FontWeight::MEDIUM)
                    })
                    .child(center(
                        tab_w/2.,
                        12.,
                        tab_w,
                        t,
                        12.,
                        if self.tab == i { TEAL } else { SUB },
                    )),
                20 + i,
                cx,
                move |s, _, _| s.tab = i,
            ))
        }
        if recent.is_empty() {
            // MainView.ts:710-711 always shows recentNone until the first transfer.
            body = body.child(center(
                width / 2.,
                rows_y+20.,
                340.,
                windrop_core::l10n::L::t(if self.tab == 1 {
                    "main.sentNone"
                } else {
                    "main.receivedNone"
                }),
                12.,
                SUB,
            ));
        }
        for (i, r) in recent.into_iter().enumerate() {
            let shift=(tab_w*self.tab as f32-x)*0.12;
            body = body.child(from_start(self.row(r, i, rows_y+56.*i as f32, width - 2.*side, false, cx), side+shift))
        }
        // Run to the window edge so rows scroll out under it. The space below
        // the last section belongs to the content (see main_content_height).
        let viewport = (height - bottom_inset - top).max(1.);
        // Keep the thumb clear of the rounded window corner.
        let track = (viewport - 10.).max(1.);
        root.child(
            at(0., top, width, viewport)
                .id("scroll")
                .track_scroll(&self.scroll)
                .overflow_y_scroll()
                .child(body.on_scroll(cx.listener(Self::wheel))),
        )
        .when(viewport < full, |root| {
            root.child(self.scrollbar(width - 6.5, 5., top, track,
                (track * viewport / full).max(28.).min(track), cx))
        })
    }
}
pub(super) fn wave(x: f32, y: f32, r: f32, t: f32) -> Div {
    let radius = r * (1. + 0.8 * motion::ease(t / 0.7));
    at(x - radius, y - radius, radius * 2., radius * 2.)
        .rounded_full()
        .border(px(2.))
        .border_color(rgb(GREEN))
        .opacity(0.7 * (1. - t / 0.7))
}
// RadarView.xaml: M16,25.5 L22,31.5 L34.5,19. Both diagonals have equal slope.
pub(super) fn check(scale: f32, t: f32) -> Div {
    let length = 18.5 * super::placement::bezier((t - 0.06) / 0.26, (0.3, 0.6, 0.2, 1.));
    at(31., 4., 50., 50.).child(
        canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                if length <= 0. {
                    return;
                }
                let pos = |x: f32, y: f32| {
                    b.origin + point(px(25. + scale * (x - 25.)), px(25. + scale * (y - 25.)))
                };
                let mut path = PathBuilder::stroke(px(2.6 * scale));
                path.move_to(pos(16., 25.5));
                path.line_to(pos(16. + length.min(6.), 25.5 + length.min(6.)));
                if length > 6. {
                    path.line_to(pos(16. + length, 37.5 - length));
                }
                if let Ok(shape) = path.build() {
                    w.paint_path(shape, rgb(GREEN));
                }
            },
        )
        .size_full(),
    )
}
