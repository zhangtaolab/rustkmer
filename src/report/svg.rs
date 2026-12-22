//! Small dependency-free SVG primitives. All user-visible text is XML-escaped.

use anyhow::{bail, Result};

#[derive(Clone, Copy, Debug)]
pub struct Scale {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
}

impl Scale {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        left: f64,
        top: f64,
        width: f64,
        height: f64,
        x_min: f64,
        x_max: f64,
        y_min: f64,
        y_max: f64,
    ) -> Result<Self> {
        if [left, top, width, height, x_min, x_max, y_min, y_max]
            .iter()
            .any(|value| !value.is_finite())
            || width <= 0.0
            || height <= 0.0
            || x_max <= x_min
            || y_max <= y_min
        {
            bail!("SVG scale requires finite positive dimensions and non-empty ranges");
        }
        Ok(Self {
            left,
            top,
            width,
            height,
            x_min,
            x_max,
            y_min,
            y_max,
        })
    }

    pub fn x(self, value: f64) -> f64 {
        self.left + (value - self.x_min) / (self.x_max - self.x_min) * self.width
    }

    pub fn y(self, value: f64) -> f64 {
        self.top + self.height - (value - self.y_min) / (self.y_max - self.y_min) * self.height
    }
}

pub fn escape(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&apos;"),
            character if character.is_control() && character != '\t' => output.push(' '),
            character => output.push(character),
        }
    }
    output
}

pub fn start(width: u32, height: u32, title: &str, description: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\" role=\"img\" aria-labelledby=\"title description\">\n<title id=\"title\">{}</title>\n<desc id=\"description\">{}</desc>\n<rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n",
        escape(title),
        escape(description)
    )
}

pub fn finish(mut svg: String) -> String {
    svg.push_str("</svg>\n");
    svg
}

#[allow(clippy::too_many_arguments)]
pub fn line(
    svg: &mut String,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    color: &str,
    width: f64,
    dash: Option<&str>,
) {
    let dash = dash.map_or_else(String::new, |value| {
        format!(" stroke-dasharray=\"{}\"", escape(value))
    });
    svg.push_str(&format!(
        "<line x1=\"{x1:.3}\" y1=\"{y1:.3}\" x2=\"{x2:.3}\" y2=\"{y2:.3}\" stroke=\"{}\" stroke-width=\"{width:.2}\"{dash}/>\n",
        escape(color)
    ));
}

pub fn polyline(svg: &mut String, points: &[(f64, f64)], color: &str, width: f64) {
    if points.is_empty() {
        return;
    }
    svg.push_str(&format!(
        "<polyline fill=\"none\" stroke=\"{}\" stroke-width=\"{width:.2}\" stroke-linejoin=\"round\" stroke-linecap=\"round\" points=\"",
        escape(color)
    ));
    for (x, y) in points {
        svg.push_str(&format!("{x:.3},{y:.3} "));
    }
    svg.push_str("\"/>\n");
}

pub fn rect(
    svg: &mut String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    fill: &str,
    stroke: Option<&str>,
) {
    let stroke = stroke.map_or_else(String::new, |colour| {
        format!(" stroke=\"{}\" stroke-width=\"0.5\"", escape(colour))
    });
    svg.push_str(&format!(
        "<rect x=\"{x:.3}\" y=\"{y:.3}\" width=\"{width:.3}\" height=\"{height:.3}\" fill=\"{}\"{stroke}/>\n",
        escape(fill)
    ));
}

pub fn circle(svg: &mut String, x: f64, y: f64, radius: f64, fill: &str, opacity: f64) {
    svg.push_str(&format!(
        "<circle cx=\"{x:.3}\" cy=\"{y:.3}\" r=\"{radius:.3}\" fill=\"{}\" fill-opacity=\"{opacity:.3}\"/>\n",
        escape(fill)
    ));
}

#[allow(clippy::too_many_arguments)]
pub fn text(
    svg: &mut String,
    x: f64,
    y: f64,
    value: &str,
    size: f64,
    anchor: &str,
    color: &str,
    bold: bool,
) {
    let weight = if bold { " font-weight=\"bold\"" } else { "" };
    svg.push_str(&format!(
        "<text x=\"{x:.3}\" y=\"{y:.3}\" font-family=\"sans-serif\" font-size=\"{size:.1}\" text-anchor=\"{}\" fill=\"{}\"{weight}>{}</text>\n",
        escape(anchor),
        escape(color),
        escape(value)
    ));
}

#[cfg(test)]
mod tests {
    use super::{escape, finish, start, text};

    #[test]
    fn escapes_text_and_emits_well_formed_document() {
        assert_eq!(escape("<&>\"'"), "&lt;&amp;&gt;&quot;&apos;");
        let mut svg = start(100, 100, "A&B", "<plot>");
        text(
            &mut svg,
            1.0,
            2.0,
            "x < y & z",
            10.0,
            "start",
            "black",
            false,
        );
        let svg = finish(svg);
        assert!(svg.contains("x &lt; y &amp; z"));
        assert!(svg.ends_with("</svg>\n"));
    }
}
