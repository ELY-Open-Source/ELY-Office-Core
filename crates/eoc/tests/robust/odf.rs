use super::container::{Parts, escape, zip};
use super::images;
use super::rng::Rng;
use super::run::Case;

const NS: &str = "urn:oasis:names:tc:opendocument:xmlns";
const PAGE: &str = r#"fo:page-width="25.4cm" fo:page-height="19.05cm" fo:margin-top="1cm" fo:margin-bottom="1cm" fo:margin-left="1cm" fo:margin-right="1cm""#;

fn declarations() -> String {
    let mut out = String::new();
    for (prefix, name) in [
        ("office", "office"),
        ("text", "text"),
        ("table", "table"),
        ("draw", "drawing"),
        ("style", "style"),
        ("svg", "svg-compatible"),
        ("fo", "xsl-fo-compatible"),
        ("presentation", "presentation"),
    ] {
        out.push_str(&format!(r#" xmlns:{prefix}="{NS}:{name}:1.0""#));
    }
    out.push_str(&format!(r#" xmlns:of="{NS}:of:1.2""#));
    out.push_str(r#" xmlns:xlink="http://www.w3.org/1999/xlink""#);
    out
}

fn package(rng: &mut Rng, media: &str, styles: &str, body: &str, picture: bool) -> Vec<u8> {
    let version = rng.pick(&["1.2", "1.3", "1.4", "1.4x"]);
    let extended = if version == "1.4x" {
        r#" xmlns:loext="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0""#
    } else {
        ""
    };
    let version = version.trim_end_matches('x');
    let names = declarations();
    let mut entries = vec![("content.xml", "text/xml"), ("styles.xml", "text/xml")];
    let mut parts: Parts = vec![
        ("mimetype".into(), media.as_bytes().to_vec()),
        (
            "content.xml".into(),
            format!(r#"<office:document-content{names}{extended} office:version="{version}"><office:automatic-styles>{styles}</office:automatic-styles><office:body>{body}</office:body></office:document-content>"#).into_bytes(),
        ),
        (
            "styles.xml".into(),
            format!(r#"<office:document-styles{names} office:version="{version}"><office:automatic-styles><style:page-layout style:name="pm1"><style:page-layout-properties {PAGE}/></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="Default" style:page-layout-name="pm1"/></office:master-styles></office:document-styles>"#).into_bytes(),
        ),
    ];
    if picture {
        entries.push(("Pictures/image1.png", "image/png"));
        parts.push(("Pictures/image1.png".into(), images::png(rng)));
    }
    let entries: String = entries
        .iter()
        .map(|(path, kind)| {
            format!(
                r#"<manifest:file-entry manifest:full-path="{path}" manifest:media-type="{kind}"/>"#
            )
        })
        .collect();
    parts.push((
        "META-INF/manifest.xml".into(),
        format!(r#"<manifest:manifest xmlns:manifest="{NS}:manifest:1.0" manifest:version="{version}"><manifest:file-entry manifest:full-path="/" manifest:media-type="{media}" manifest:version="{version}"/>{entries}</manifest:manifest>"#).into_bytes(),
    ));
    zip(&parts, rng.one_in(2))
}

fn media(name: &str, template: bool) -> String {
    let suffix = if template { "-template" } else { "" };
    format!("application/vnd.oasis.opendocument.{name}{suffix}")
}

fn paragraph(rng: &mut Rng, styles: usize, expect: &mut Vec<String>) -> String {
    // The page style starts a section, like the first paragraph does without naming one.
    let mut out = match rng.below(8) {
        0 => r#"<text:p text:style-name="Page">"#,
        _ => "<text:p>",
    }
    .to_owned();
    for _ in 0..rng.below(4) {
        let text = rng.text();
        let content = escape(&text);
        out.push_str(&if styles > 0 && rng.one_in(2) {
            format!(
                r#"<text:span text:style-name="T{}">{content}</text:span>"#,
                rng.below(styles)
            )
        } else {
            content
        });
        expect.push(text);
    }
    if rng.one_in(6) {
        out.push_str("<text:tab/>");
    }
    out.push_str("</text:p>");
    out
}

fn text_styles(rng: &mut Rng) -> (usize, String) {
    let count = rng.below(4);
    let out = (0..count)
        .map(|n| {
            let property = match rng.below(4) {
                0 => r#"fo:font-weight="bold""#.to_owned(),
                1 => r#"fo:font-style="italic""#.to_owned(),
                2 => format!(r##"fo:color="#{:06x}""##, rng.below(1 << 24)),
                _ => format!(r#"fo:font-size="{}pt""#, rng.between(6, 48)),
            };
            format!(r#"<style:style style:name="T{n}" style:family="text"><style:text-properties {property}/></style:style>"#)
        })
        .collect();
    (count, out)
}

pub fn text(rng: &mut Rng, template: bool) -> Case {
    let mut expect = Vec::new();
    let (count, mut styles) = text_styles(rng);
    styles.push_str(r#"<style:style style:name="Page" style:family="paragraph" style:master-page-name="Default"/>"#);
    let mut body = String::new();
    for index in 0..1 + rng.below(6) {
        if rng.one_in(4) {
            let columns = 1 + rng.below(3);
            body.push_str(&format!(
                r#"<table:table table:name="Table{index}"><table:table-column table:number-columns-repeated="{columns}"/>"#
            ));
            for _ in 0..1 + rng.below(3) {
                body.push_str("<table:table-row>");
                for _ in 0..columns {
                    let value = rng.text();
                    body.push_str(&format!(
                        r#"<table:table-cell office:value-type="string"><text:p>{}</text:p></table:table-cell>"#,
                        escape(&value)
                    ));
                    expect.push(value);
                }
                body.push_str("</table:table-row>");
            }
            body.push_str("</table:table>");
        } else {
            body.push_str(&paragraph(rng, count, &mut expect));
        }
    }
    body.push_str(&paragraph(rng, count, &mut expect));
    let body = format!("<office:text>{body}</office:text>");
    let media = media("text", template);
    Case::valid(package(rng, &media, &styles, &body, false), expect)
}

pub fn sheet(rng: &mut Rng, template: bool) -> Case {
    let mut expect = Vec::new();
    let mut body = String::new();
    let count = 1 + rng.below(3);
    let rule = rng.one_in(3);
    if rule {
        let at = 1 + rng.below(count);
        body.push_str(&format!(
            r#"<table:content-validations><table:content-validation table:name="v1" table:condition="of:is-true-formula([.A1]&gt;0)" table:base-cell-address="S{at}.A1"/></table:content-validations>"#
        ));
    }
    for n in 1..=count {
        let title = super::ooxml::title(rng, n);
        body.push_str(&format!(
            r#"<table:table table:name="S{title}"><table:table-column table:number-columns-repeated="16384"/>"#
        ));
        if rule {
            body.push_str(r#"<table:table-row><table:table-cell/><table:table-cell table:content-validation-name="v1" office:value-type="float" office:value="4"><text:p>4</text:p></table:table-cell></table:table-row>"#);
        }
        for _ in 0..1 + rng.below(6) {
            if rng.one_in(3) {
                body.push_str(&format!(
                    r#"<table:table-row table:number-rows-repeated="{}"><table:table-cell table:number-columns-repeated="16384"/></table:table-row>"#,
                    2 + rng.below(50)
                ));
            }
            body.push_str("<table:table-row>");
            for _ in 0..1 + rng.below(5) {
                body.push_str(&match rng.below(5) {
                    0 => {
                        let value = rng.text();
                        let cell = format!(
                            r#"<table:table-cell office:value-type="string"><text:p>{}</text:p></table:table-cell>"#,
                            escape(&value)
                        );
                        expect.push(value);
                        cell
                    }
                    1 => r#"<table:table-cell office:value-type="boolean" office:boolean-value="true"><text:p>TRUE</text:p></table:table-cell>"#.to_owned(),
                    2 => format!(
                        r#"<table:table-cell table:formula="of:=SUM([.H1:.H4])+{0}" office:value-type="float" office:value="{0}"><text:p>{0}</text:p></table:table-cell>"#,
                        rng.below(1000)
                    ),
                    3 => format!(r#"<table:table-cell table:number-columns-repeated="{}"/>"#, 1 + rng.below(4)),
                    _ => {
                        let value = rng.between(-1_000_000, 1_000_000) as f64 / 64.0;
                        format!(
                            r#"<table:table-cell office:value-type="float" office:value="{value}"><text:p>{value}</text:p></table:table-cell>"#
                        )
                    }
                });
            }
            body.push_str("</table:table-row>");
        }
        body.push_str("</table:table>");
    }
    let body = format!("<office:spreadsheet>{body}</office:spreadsheet>");
    let media = media("spreadsheet", template);
    Case::valid(package(rng, &media, "", &body, false), expect)
}

pub fn slides(rng: &mut Rng, template: bool) -> Case {
    let mut expect = Vec::new();
    let mut body = String::new();
    let picture = rng.one_in(2);
    for n in 1..=1 + rng.below(3) {
        body.push_str(&format!(
            r#"<draw:page draw:name="Slide {n}" draw:master-page-name="Default">"#
        ));
        for index in 0..rng.below(4) + usize::from(picture) {
            let place = format!(
                r#"svg:x="{}cm" svg:y="{}cm" svg:width="{}cm" svg:height="{}cm""#,
                rng.below(12),
                rng.below(9),
                1 + rng.below(12),
                1 + rng.below(9)
            );
            if picture && index == 0 {
                body.push_str(&format!(
                    r#"<draw:frame {place}><draw:image xlink:href="Pictures/image1.png" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/></draw:frame>"#
                ));
                continue;
            }
            let value = rng.text();
            body.push_str(&format!(
                r#"<draw:frame {place}><draw:text-box><text:p>{}</text:p></draw:text-box></draw:frame>"#,
                escape(&value)
            ));
            expect.push(value);
        }
        body.push_str("</draw:page>");
    }
    let body = format!("<office:presentation>{body}</office:presentation>");
    let media = media("presentation", template);
    Case::valid(package(rng, &media, "", &body, picture), expect)
}
