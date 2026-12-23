//! A chart written whole for a deck that did not have it: as a .pptx draws it, with a
//! sheet of its values, and as an .odp does.

use std::collections::BTreeMap;

use lite_impress_core::foreign::{Axis, Chart, Rgba, Series};
use lite_office::keep;
use lite_office::xml::{escape, escape_attr};

const DECL: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

fn kind<'a>(c: &'a Chart, s: &'a Series) -> &'a str {
    if s.kind.is_empty() { &c.kind } else { &s.kind }
}

fn hex(c: Rgba) -> String {
    format!("{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn rows(c: &Chart) -> usize {
    c.series.iter().map(|s| s.values.len().max(s.xs.len())).max().unwrap_or(0).max(c.names.len())
}

/// The letters of a column, from 0.
fn letter(mut n: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, char::from(b'A' + (n % 26) as u8));
        if n < 26 {
            return s;
        }
        n = n / 26 - 1;
    }
}

/// The columns of the sheet: a heading and its cells, words or numbers. The first holds
/// the names; then every series, after its own places along when it has some.
struct Column {
    head: String,
    words: Vec<String>,
    numbers: Vec<Option<f64>>,
}

/// The sheet of a chart, and for each series the column of its places and of its values.
fn sheet(c: &Chart) -> (Vec<Column>, Vec<(usize, usize)>) {
    let n = rows(c);
    let mut all = vec![Column { head: String::new(), words: (0..n).map(|i| c.names.get(i).cloned().unwrap_or_default()).collect(), numbers: Vec::new() }];
    let mut at = Vec::new();
    let mut last: Option<(usize, &[f64])> = None;
    for s in &c.series {
        let mut along = 0;
        if kind(c, s) == "scatter" {
            along = match last {
                Some((k, xs)) if xs == s.xs => k,
                _ => {
                    let own = |i: usize| s.xs.get(i).copied().or(Some(i as f64 + 1.0).filter(|_| s.xs.is_empty()));
                    all.push(Column { head: "X".into(), words: Vec::new(), numbers: (0..n).map(own).collect() });
                    all.len() - 1
                }
            };
            last = Some((along, &s.xs));
        }
        all.push(Column { head: s.name.clone(), words: Vec::new(), numbers: (0..n).map(|i| s.values.get(i).copied().flatten()).collect() });
        at.push((along, all.len() - 1));
    }
    (all, at)
}

/// The values as a workbook, for the program that edits the chart.
pub fn workbook(c: &Chart) -> Option<Vec<u8>> {
    let (cols, _) = sheet(c);
    let n = rows(c);
    let text = |at: String, s: &str| if s.is_empty() { String::new() } else { format!("<c r=\"{at}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>", escape(s)) };
    let mut out = format!("<row r=\"1\">{}</row>", cols.iter().enumerate().map(|(k, q)| text(format!("{}1", letter(k)), &q.head)).collect::<String>());
    for r in 0..n {
        out.push_str(&format!("<row r=\"{}\">", r + 2));
        for (k, q) in cols.iter().enumerate() {
            let at = format!("{}{}", letter(k), r + 2);
            match q.numbers.get(r).copied().flatten() {
                Some(v) => out.push_str(&format!("<c r=\"{at}\"><v>{v}</v></c>")),
                None => out.push_str(&text(at, q.words.get(r).map_or("", String::as_str))),
            }
        }
        out.push_str("</row>");
    }
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
    let kind = "application/vnd.openxmlformats-officedocument.spreadsheetml";
    let parts: BTreeMap<String, Vec<u8>> = [
        ("[Content_Types].xml", format!("{DECL}<Types xmlns=\"{PACKAGE}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"{kind}.sheet.main+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"{kind}.worksheet+xml\"/></Types>")),
        ("_rels/.rels", format!("{DECL}<Relationships xmlns=\"{PACKAGE}/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>")),
        ("xl/workbook.xml", format!("{DECL}<workbook xmlns=\"{MAIN}\" xmlns:r=\"{REL}\"><sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>")),
        ("xl/_rels/workbook.xml.rels", format!("{DECL}<Relationships xmlns=\"{PACKAGE}/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>")),
        ("xl/worksheets/sheet1.xml", format!("{DECL}<worksheet xmlns=\"{MAIN}\"><sheetData>{out}</sheetData></worksheet>")),
    ]
    .into_iter()
    .map(|(n, s)| (n.to_string(), s.into_bytes()))
    .collect();
    keep::write_package(&parts)
}

/// `ppt/charts/chart1.xml`; its values are in the relationship `rId1`.
pub fn drawing(c: &Chart) -> String {
    let (cols, at) = sheet(c);
    let n = rows(c);
    let range = |k: usize| format!("Sheet1!${0}$2:${0}${1}", letter(k), n + 1);
    let words = |k: usize, v: &[String]| {
        let pts: String = v.iter().enumerate().filter(|p| !p.1.is_empty()).map(|(i, s)| format!("<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", escape(s))).collect();
        format!("<c:strRef><c:f>{}</c:f><c:strCache><c:ptCount val=\"{}\"/>{pts}</c:strCache></c:strRef>", range(k), v.len())
    };
    let numbers = |k: usize| {
        let v = &cols[k].numbers;
        let pts: String = v.iter().enumerate().filter_map(|(i, v)| Some(format!("<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", (*v)?))).collect();
        format!("<c:numRef><c:f>{}</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val=\"{}\"/>{pts}</c:numCache></c:numRef>", range(k), v.len())
    };
    let mut groups: Vec<((&str, bool), String)> = Vec::new();
    for (i, s) in c.series.iter().enumerate() {
        let k = kind(c, s);
        let (along, values) = at[i];
        let mut ser = format!("<c:ser><c:idx val=\"{i}\"/><c:order val=\"{i}\"/>");
        if !s.name.is_empty() {
            ser.push_str(&format!("<c:tx><c:strRef><c:f>Sheet1!${}$1</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>{}</c:v></c:pt></c:strCache></c:strRef></c:tx>", letter(values), escape(&s.name)));
        }
        if let Some(q) = s.color.filter(|_| !matches!(k, "pie" | "doughnut")) {
            let fill = format!("<a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill>", hex(q));
            ser.push_str(&match k {
                "line" | "radar" => format!("<c:spPr><a:ln w=\"28575\" cap=\"rnd\">{fill}<a:round/></a:ln></c:spPr><c:marker><c:symbol val=\"none\"/></c:marker>"),
                "scatter" if s.joined => format!("<c:spPr><a:ln w=\"28575\" cap=\"rnd\">{fill}<a:round/></a:ln></c:spPr><c:marker><c:symbol val=\"circle\"/><c:size val=\"5\"/><c:spPr>{fill}</c:spPr></c:marker>"),
                "scatter" => format!("<c:spPr><a:ln w=\"19050\"><a:noFill/></a:ln></c:spPr><c:marker><c:symbol val=\"circle\"/><c:size val=\"6\"/><c:spPr>{fill}</c:spPr></c:marker>"),
                "bar" | "column" => format!("<c:spPr>{fill}</c:spPr><c:invertIfNegative val=\"0\"/>"),
                _ => format!("<c:spPr>{fill}</c:spPr>"),
            });
        }
        if !c.says.is_empty() && !s.mute {
            let on = |w: &str| u8::from(c.says == w);
            ser.push_str(&format!("<c:dLbls><c:showLegendKey val=\"0\"/><c:showVal val=\"{}\"/><c:showCatName val=\"0\"/><c:showSerName val=\"0\"/><c:showPercent val=\"{}\"/><c:showBubbleSize val=\"0\"/></c:dLbls>", on("value"), on("percent")));
        }
        if k == "scatter" {
            ser.push_str(&format!("<c:xVal>{}</c:xVal><c:yVal>{}</c:yVal>", numbers(along), numbers(values)));
        } else {
            if !c.names.is_empty() {
                ser.push_str(&format!("<c:cat>{}</c:cat>", words(0, &cols[0].words)));
            }
            ser.push_str(&format!("<c:val>{}</c:val>", numbers(values)));
            if k == "line" {
                ser.push_str("<c:smooth val=\"0\"/>");
            }
        }
        ser.push_str("</c:ser>");
        let k = (k, s.second);
        match groups.iter_mut().find(|g| g.0 == k) {
            Some(g) => g.1.push_str(&ser),
            None => groups.push((k, ser)),
        }
    }
    let row = if c.shares { "percentStacked" } else if c.stacked { "stacked" } else { "standard" };
    let plots: String = groups.iter().map(|((k, second), s)| (*k, s, if *second { "<c:axId val=\"333\"/><c:axId val=\"444\"/>" } else { "<c:axId val=\"111\"/><c:axId val=\"222\"/>" })).map(|(k, s, ids)| match k {
        "bar" | "column" => format!("<c:barChart><c:barDir val=\"{}\"/><c:grouping val=\"{}\"/><c:varyColors val=\"0\"/>{s}<c:gapWidth val=\"100\"/>{}{ids}</c:barChart>", if k == "bar" { "bar" } else { "col" }, if c.stacked { row } else { "clustered" }, if c.stacked { "<c:overlap val=\"100\"/>" } else { "" }),
        "line" => format!("<c:lineChart><c:grouping val=\"{row}\"/><c:varyColors val=\"0\"/>{s}<c:marker val=\"1\"/>{ids}</c:lineChart>"),
        "area" => format!("<c:areaChart><c:grouping val=\"{row}\"/><c:varyColors val=\"0\"/>{s}{ids}</c:areaChart>"),
        "pie" => format!("<c:pieChart><c:varyColors val=\"1\"/>{s}<c:firstSliceAng val=\"0\"/></c:pieChart>"),
        "radar" => format!("<c:radarChart><c:radarStyle val=\"marker\"/><c:varyColors val=\"0\"/>{s}{ids}</c:radarChart>"),
        "doughnut" => format!("<c:doughnutChart><c:varyColors val=\"1\"/>{s}<c:firstSliceAng val=\"0\"/><c:holeSize val=\"50\"/></c:doughnutChart>"),
        _ => format!("<c:scatterChart><c:scatterStyle val=\"lineMarker\"/><c:varyColors val=\"0\"/>{s}{ids}</c:scatterChart>"),
    }).collect();
    let round = groups.iter().all(|g| matches!(g.0 .0, "pie" | "doughnut"));
    let across = groups.iter().any(|g| g.0 .0 == "bar");
    let scatter = groups.iter().any(|g| g.0 .0 == "scatter");
    let title = |t: &str| if t.is_empty() { String::new() } else { format!("<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{}</a:t></a:r></a:p></c:rich></c:tx><c:overlay val=\"0\"/></c:title>", escape(t)) };
    let axes = if round {
        String::new()
    } else {
        let end = |k: &str, v: Option<f64>| v.map_or(String::new(), |v| format!("<c:{k} val=\"{v}\"/>"));
        let one = |tag: &str, (id, cross): (u32, u32), pos: &str, grid: &str, a: &Axis, rest: &str| format!("<c:{tag}><c:axId val=\"{id}\"/><c:scaling><c:orientation val=\"{}\"/>{}{}</c:scaling><c:delete val=\"{}\"/><c:axPos val=\"{pos}\"/>{grid}{}<c:majorTickMark val=\"none\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/><c:crossAx val=\"{cross}\"/><c:crosses val=\"{}\"/>{rest}</c:{tag}>", if tag == "catAx" && c.reversed { "maxMin" } else { "minMax" }, end("max", a.ends.1), end("min", a.ends.0), u8::from(id == 333), title(&a.title), if (id == 444) != (c.reversed && tag == "valAx") { "max" } else { "autoZero" });
        let grid = "<c:majorGridlines><c:spPr><a:ln w=\"9525\"><a:solidFill><a:srgbClr val=\"d9d9d9\"/></a:solidFill></a:ln></c:spPr></c:majorGridlines>";
        let (low, side) = if across { ("l", "b") } else { ("b", "l") };
        let words = "<c:auto val=\"1\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset val=\"100\"/><c:noMultiLvlLbl val=\"0\"/>";
        let across = Axis { title: c.across.clone(), ends: if scatter { c.along } else { (None, None) } };
        let first = if scatter { one("valAx", (111, 222), low, "", &across, "") } else { one("catAx", (111, 222), low, "", &across, words) };
        let more = if c.series.iter().any(|s| s.second) { one("valAx", (444, 333), "r", "", &c.up[1], "") + &one("catAx", (333, 444), low, "", &Axis::default(), words) } else { String::new() };
        first + &one("valAx", (222, 111), side, grid, &c.up[0], "") + &more
    };
    let title = title(&c.title) + if c.title.is_empty() { "<c:autoTitleDeleted val=\"1\"/>" } else { "<c:autoTitleDeleted val=\"0\"/>" };
    let legend = if c.legend { "<c:legend><c:legendPos val=\"b\"/><c:overlay val=\"0\"/></c:legend>" } else { "" };
    format!("{DECL}<c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><c:roundedCorners val=\"0\"/><c:chart>{title}<c:plotArea><c:layout/>{plots}{axes}</c:plotArea>{legend}<c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart><c:externalData r:id=\"rId1\"><c:autoUpdate val=\"0\"/></c:externalData></c:chartSpace>")
}

/// `content.xml` of a chart in an OpenDocument file, `w` by `h` as lengths. Its name
/// spaces are declared by who writes it.
pub fn object(c: &Chart, w: &str, h: &str) -> String {
    let (cols, at) = sheet(c);
    let n = rows(c);
    let range = |k: usize| format!("local-table.${0}$2:.${0}${1}", letter(k), n + 1);
    let class = |k: &str| match k {
        "bar" | "column" => "chart:bar",
        "line" => "chart:line",
        "area" => "chart:area",
        "pie" => "chart:circle",
        "doughnut" => "chart:ring",
        "radar" => "chart:radar",
        _ => "chart:scatter",
    };
    let mut styles = format!(
        "<style:style style:name=\"ch1\" style:family=\"chart\"><style:graphic-properties draw:stroke=\"none\" draw:fill=\"none\"/></style:style>\
         <style:style style:name=\"pa\" style:family=\"chart\"><style:chart-properties chart:vertical=\"{}\" chart:stacked=\"{}\" chart:percentage=\"{}\" chart:include-hidden-cells=\"false\" chart:treat-empty-cells=\"leave-gap\"/></style:style>\
         <style:style style:name=\"gr\" style:family=\"chart\"><style:graphic-properties svg:stroke-color=\"#d9d9d9\"/></style:style>",
        c.kind == "bar" || c.series.iter().any(|s| s.kind == "bar"),
        c.stacked && !c.shares,
        c.shares
    );
    let mark = match c.says.as_str() {
        "value" => " chart:data-label-number=\"value\"",
        "percent" => " chart:data-label-number=\"percentage\"",
        _ => "",
    };
    let mut series = String::new();
    let mut last = 0;
    for (i, s) in c.series.iter().enumerate() {
        let k = kind(c, s);
        let (along, values) = at[i];
        let mark = if s.mute { "" } else { mark };
        let look = match s.color.map(hex) {
            Some(q) if matches!(k, "line" | "radar") => format!("<style:chart-properties chart:symbol-type=\"none\"{mark}/><style:graphic-properties draw:stroke=\"solid\" svg:stroke-width=\"0.08cm\" svg:stroke-color=\"#{q}\" draw:fill-color=\"#{q}\"/>"),
            Some(q) if k == "scatter" && s.joined => format!("<style:chart-properties chart:symbol-type=\"automatic\"{mark}/><style:graphic-properties draw:stroke=\"solid\" svg:stroke-width=\"0.08cm\" svg:stroke-color=\"#{q}\" draw:fill-color=\"#{q}\"/>"),
            Some(q) if k == "scatter" => format!("<style:chart-properties chart:symbol-type=\"automatic\"{mark}/><style:graphic-properties draw:stroke=\"none\" svg:stroke-color=\"#{q}\" draw:fill-color=\"#{q}\"/>"),
            Some(q) if !matches!(k, "pie" | "doughnut") => format!("<style:chart-properties{mark}/><style:graphic-properties draw:stroke=\"none\" draw:fill=\"solid\" draw:fill-color=\"#{q}\"/>"),
            _ => format!("<style:chart-properties{mark}/>"),
        };
        styles.push_str(&format!("<style:style style:name=\"s{i}\" style:family=\"chart\">{look}</style:style>"));
        let domain = if along > 0 && along != last { format!("<chart:domain table:cell-range-address=\"{}\"/>", range(along)) } else { String::new() };
        last = along;
        let named = if s.name.is_empty() { String::new() } else { format!(" chart:label-cell-address=\"local-table.${}$1\"", letter(values)) };
        series.push_str(&format!("<chart:series chart:style-name=\"s{i}\" chart:values-cell-range-address=\"{}\"{named}{} chart:class=\"{}\">{domain}<chart:data-point chart:repeated=\"{n}\"/></chart:series>", range(values), if s.second { " chart:attached-axis=\"secondary-y\"" } else { "" }, class(k)));
    }
    let word = |s: &str| format!("<table:table-cell office:value-type=\"string\"><text:p>{}</text:p></table:table-cell>", escape(s));
    let head: String = cols.iter().map(|q| word(&q.head)).collect();
    let body: String = (0..n)
        .map(|r| {
            let cells: String = cols
                .iter()
                .map(|q| match (q.numbers.get(r).copied().flatten(), q.words.get(r)) {
                    (Some(v), _) => format!("<table:table-cell office:value-type=\"float\" office:value=\"{v}\"><text:p>{v}</text:p></table:table-cell>"),
                    (None, Some(s)) => word(s),
                    _ => "<table:table-cell/>".into(),
                })
                .collect();
            format!("<table:table-row>{cells}</table:table-row>")
        })
        .collect();
    let title = |t: &str| if t.is_empty() { String::new() } else { format!("<chart:title><text:p>{}</text:p></chart:title>", escape(t)) };
    let mut axes = String::new();
    let end = |k: &str, v: Option<f64>| v.map_or(String::new(), |v| format!(" chart:{k}=\"{v}\""));
    styles.push_str(&format!("<style:style style:name=\"ax\" style:family=\"chart\"><style:chart-properties chart:display-label=\"true\" chart:visible=\"true\"{}{}{}/></style:style>", if c.reversed { " chart:reverse-direction=\"true\"" } else { "" }, end("minimum", c.along.0), end("maximum", c.along.1)));
    for (i, a) in c.up.iter().enumerate().take(1 + usize::from(c.series.iter().any(|s| s.second))) {
        styles.push_str(&format!("<style:style style:name=\"up{i}\" style:family=\"chart\"><style:chart-properties chart:display-label=\"true\" chart:visible=\"true\"{}{}{}/></style:style>", end("minimum", a.ends.0), end("maximum", a.ends.1), if c.reversed && i == 0 { " chart:axis-position=\"end\"" } else { "" }));
        axes.push_str(&format!("<chart:axis chart:dimension=\"y\" chart:name=\"{}-y\" chart:style-name=\"up{i}\">{}{}</chart:axis>", ["primary", "secondary"][i], title(&a.title), if i == 0 { "<chart:grid chart:style-name=\"gr\" chart:class=\"major\"/>" } else { "" }));
    }
    let (across, title) = (title(&c.across), title(&c.title));
    let legend = if c.legend { "<chart:legend chart:legend-position=\"bottom\"/>" } else { "" };
    let categories = if c.names.is_empty() || c.kind == "scatter" { String::new() } else { format!("<chart:categories table:cell-range-address=\"{}\"/>", range(0)) };
    format!(
        "<office:document-content office:version=\"1.3\"><office:automatic-styles>{styles}</office:automatic-styles><office:body><office:chart>\
         <chart:chart svg:width=\"{}\" svg:height=\"{}\" chart:class=\"{}\" chart:style-name=\"ch1\">{title}{legend}\
         <chart:plot-area chart:style-name=\"pa\" chart:data-source-has-labels=\"both\">\
         <chart:axis chart:dimension=\"x\" chart:name=\"primary-x\" chart:style-name=\"ax\">{across}{categories}</chart:axis>{axes}{series}</chart:plot-area>\
         <table:table table:name=\"local-table\"><table:table-header-columns><table:table-column/></table:table-header-columns><table:table-columns><table:table-column table:number-columns-repeated=\"{}\"/></table:table-columns>\
         <table:table-header-rows><table:table-row>{head}</table:table-row></table:table-header-rows><table:table-rows>{body}</table:table-rows></table:table>\
         </chart:chart></office:chart></office:body></office:document-content>",
        escape_attr(w),
        escape_attr(h),
        class(&c.kind),
        cols.len().max(2) - 1
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_have_letters() {
        assert_eq!([0, 25, 26, 701, 702].map(letter), ["A", "Z", "AA", "ZZ", "AAA"]);
    }

    #[test]
    fn an_opendocument_chart_reads_as_it_was() {
        for k in ["column", "bar", "line", "area", "pie", "doughnut", "scatter", "radar"] {
            let one = |name: &str, v: [f64; 2], color| Series { name: name.into(), values: vec![Some(v[0]), None, Some(v[1])], xs: if k == "scatter" { vec![1.0, 2.5, 4.0] } else { Vec::new() }, color: Some(color), kind: k.into(), second: false, mute: false, joined: k == "scatter" };
            let mut c = Chart { kind: k.into(), title: "A & B".into(), names: vec!["x".into(), "y".into(), "z".into()], series: vec![one("One", [1.0, 2.5], [1, 2, 3, 255])], stacked: k == "bar", shares: k == "bar", legend: true, across: if matches!(k, "pie" | "doughnut") { "" } else { "Along" }.into(), up: [Axis { title: "Up & on".into(), ends: (Some(-5.0), None) }, Axis::default()], along: if k == "scatter" { (Some(0.5), None) } else { (None, None) }, reversed: k == "bar", says: if k == "pie" { "percent" } else { "value" }.into() };
            if !matches!(k, "pie" | "doughnut") {
                c.series.push(Series { mute: true, joined: false, ..one("Two", [-3.0, 8.0], [200, 2, 3, 255]) });
                if k == "line" {
                    (c.series[1].second, c.up[1]) = (true, Axis { title: "Other".into(), ends: (None, Some(90.5)) });
                }
            }
            let s = lite_office::xml::declare(&object(&c, "10cm", "5cm")).unwrap();
            let mut back = super::super::odp::chart(&s).unwrap();
            if matches!(k, "pie" | "doughnut") {
                // Every slice has its own color.
                back.series[0].color = c.series[0].color;
            }
            assert_eq!(back, c, "{k}");
        }
    }
}
