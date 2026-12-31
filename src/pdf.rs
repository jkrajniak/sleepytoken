//! `REPORT.pdf`: the morning report with charts. [`layout`] turns [`ReportData`] into pages of
//! draw operations, and [`render`] writes those with `krilla`. The fonts are built in, so it
//! reads the same on every machine and needs no other program.

use anyhow::{Context, Result, anyhow};
use krilla::Data;
use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point, Rect};
use krilla::metadata::Metadata;
use krilla::page::PageSettings;
use krilla::paint::Fill;
use krilla::text::{Font, TextDirection};
use ttf_parser::Face;

use crate::report::{
    AgentRow, DISCARD_NOTE, KEEP_NOTE, NOTHING_PICKED, NextSteps, POWERSHELL_NOTE, ReportData,
    TaskEntry, Waiting, count,
};

static REGULAR: &[u8] = include_bytes!("../assets/fonts/NotoSans-Regular.ttf");
static BOLD: &[u8] = include_bytes!("../assets/fonts/NotoSans-Bold.ttf");
static MONO: &[u8] = include_bytes!("../assets/fonts/NotoSansMono-Regular.ttf");

// A4, in points.
const WIDTH: f32 = 595.0;
const HEIGHT: f32 = 842.0;
const MARGIN: f32 = 40.0;
const INNER: f32 = WIDTH - 2.0 * MARGIN;
/// Where the text of a page ends: the page number sits below it.
const BOTTOM: f32 = HEIGHT - 48.0;

type Color = (u8, u8, u8);
const NAVY: Color = (24, 32, 62);
const INK: Color = (30, 34, 44);
const MUTED: Color = (102, 108, 122);
const PALE: Color = (243, 244, 248);
const WHITE: Color = (255, 255, 255);
const MOON: Color = (244, 190, 72);
const GREEN: Color = (30, 132, 87);
const AMBER: Color = (176, 112, 8);
const RED: Color = (184, 52, 52);
const BLUE: Color = (45, 99, 186);
const VIOLET: Color = (112, 78, 170);
const GREY: Color = (130, 135, 148);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Regular,
    Bold,
    Mono,
}

#[derive(Debug, Clone)]
enum Op {
    /// `y` is the baseline.
    Text {
        x: f32,
        y: f32,
        size: f32,
        style: Style,
        color: Color,
        text: String,
    },
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: Color,
    },
    Circle {
        x: f32,
        y: f32,
        r: f32,
        color: Color,
    },
}

/// The faces of the built-in fonts, to measure text and to know which characters they have.
struct Faces {
    regular: Face<'static>,
    bold: Face<'static>,
    mono: Face<'static>,
}

impl Faces {
    fn load() -> Result<Self> {
        let face = |data| Face::parse(data, 0).context("a built-in font cannot be read");
        Ok(Faces {
            regular: face(REGULAR)?,
            bold: face(BOLD)?,
            mono: face(MONO)?,
        })
    }

    fn get(&self, style: Style) -> &Face<'static> {
        match style {
            Style::Regular => &self.regular,
            Style::Bold => &self.bold,
            Style::Mono => &self.mono,
        }
    }

    /// `text` with every character the font has no glyph for replaced, so none is drawn as
    /// nothing. Joiners and variation selectors, which only shape emoji, are dropped.
    fn clean(&self, style: Style, text: &str) -> String {
        let face = self.get(style);
        let has = |c| face.glyph_index(c).is_some();
        let missing = if has('\u{fffd}') { '\u{fffd}' } else { '?' };
        text.chars()
            .filter(|c| !matches!(c, '\u{200d}' | '\u{fe00}'..='\u{fe0f}'))
            .map(|c| if c.is_control() { ' ' } else { c })
            .map(|c| if has(c) { c } else { missing })
            .collect()
    }

    /// The width of `text`, which [`Faces::clean`] has been over. Kerning and ligatures only
    /// make the drawn text narrower, or wider by very little.
    fn width(&self, style: Style, size: f32, text: &str) -> f32 {
        let face = self.get(style);
        let units: u32 = text
            .chars()
            .filter_map(|c| face.glyph_index(c))
            .map(|g| u32::from(face.glyph_hor_advance(g).unwrap_or(0)))
            .sum();
        units as f32 * size / f32::from(face.units_per_em())
    }

    /// `text` as lines no wider than `max`: broken at spaces, a long path after a separator,
    /// and anything still too long between characters.
    fn wrap(&self, style: Style, size: f32, text: &str, max: f32) -> Vec<String> {
        // A little room for what measuring character by character misses.
        let max = max * 0.98;
        let fits = |s: &str| self.width(style, size, s) <= max;
        let mut lines = Vec::new();
        let mut line = String::new();
        for (i, word) in text.split(' ').enumerate() {
            let joined = if i == 0 {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if fits(&joined) {
                line = joined;
                continue;
            }
            if !line.trim().is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            line.clear();
            let mut rest = word.to_string();
            while !fits(&rest) {
                let mut end = 0;
                for (at, c) in rest.char_indices() {
                    if !fits(&rest[..at + c.len_utf8()]) {
                        break;
                    }
                    end = at + c.len_utf8();
                }
                // At least one character, so this ends however narrow `max` is.
                let end = end.max(rest.chars().next().map_or(0, char::len_utf8));
                let end = rest[..end]
                    .rfind(['/', '\\'])
                    .map(|at| at + 1)
                    .filter(|at| *at > end / 2)
                    .unwrap_or(end);
                lines.push(rest[..end].to_string());
                rest.drain(..end);
            }
            line = rest;
        }
        if !line.is_empty() || lines.is_empty() {
            lines.push(line);
        }
        lines
    }

    /// A command as lines that still run when copied out of the PDF together: smaller type
    /// first, then lines ending in the shell's continuation mark.
    fn command(&self, text: &str, max: f32) -> (f32, Vec<String>) {
        let text = self.clean(Style::Mono, text);
        // A shell reads on after `&&`, so each half gets a line of its own.
        let parts: Vec<&str> = text.split_inclusive(" && ").map(str::trim_end).collect();
        let widest = |size| {
            parts
                .iter()
                .map(|p| self.width(Style::Mono, size, p))
                .fold(0.0, f32::max)
        };
        let mut size: f32 = 8.0;
        while size > 6.0 && widest(size) > max * 0.98 {
            size -= 0.5;
        }
        let mark = if cfg!(windows) { "`" } else { "\\" };
        let room = max - self.width(Style::Mono, size, " \\");
        let mut lines = Vec::new();
        for part in parts {
            let mut rest = part;
            while self.width(Style::Mono, size, rest) > max * 0.98 {
                let mut end = 0;
                for (at, c) in rest.char_indices() {
                    if self.width(Style::Mono, size, &rest[..at + c.len_utf8()]) > room * 0.98 {
                        break;
                    }
                    end = at + c.len_utf8();
                }
                let end = end.max(rest.chars().next().map_or(0, char::len_utf8));
                // After a space where there is one. PowerShell cannot continue inside a word,
                // but sh can, so a long path is still cut.
                let end = rest[..end]
                    .rfind(' ')
                    .map(|at| at + 1)
                    .filter(|at| *at > 0)
                    .unwrap_or(end);
                lines.push(format!("{}{mark}", &rest[..end]));
                rest = &rest[end..];
            }
            lines.push(rest.to_string());
        }
        (size, lines)
    }
}

/// The pages being filled, top to bottom.
struct Layout {
    faces: Faces,
    pages: Vec<Vec<Op>>,
    y: f32,
}

impl Layout {
    fn push(&mut self, op: Op) {
        if let Some(page) = self.pages.last_mut() {
            page.push(op);
        }
    }

    /// Starts a new page unless `height` still fits on this one.
    fn need(&mut self, height: f32) {
        if self.y + height > BOTTOM {
            self.pages.push(Vec::new());
            self.y = MARGIN;
        }
    }

    fn gap(&mut self, height: f32) {
        self.y += height;
    }

    fn text(&mut self, x: f32, y: f32, size: f32, style: Style, color: Color, text: &str) {
        let text = self.faces.clean(style, text);
        self.push(Op::Text {
            x,
            y,
            size,
            style,
            color,
            text,
        });
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        self.push(Op::Rect { x, y, w, h, color });
    }

    /// Wrapped text from the cursor down, `indent` in from the margin.
    fn paragraph(&mut self, indent: f32, size: f32, style: Style, color: Color, text: &str) {
        let text = self.faces.clean(style, text);
        let step = size * 1.45;
        for line in self.faces.wrap(style, size, &text, INNER - indent) {
            self.need(step);
            self.text(MARGIN + indent, self.y + size, size, style, color, &line);
            self.y += step;
        }
    }

    /// Text on a shaded background, one strip a line, so it can run over a page break.
    fn shaded(&mut self, indent: f32, size: f32, style: Style, lines: &[String]) {
        let step = size * 1.5;
        for line in lines {
            self.need(step);
            self.rect(MARGIN + indent, self.y, INNER - indent, step + 0.3, PALE);
            self.text(MARGIN + indent + 6.0, self.y + size, size, style, INK, line);
            self.y += step;
        }
    }

    fn command(&mut self, indent: f32, command: &str) {
        let (size, lines) = self.faces.command(command, INNER - indent - 12.0);
        // Kept on one page where it can be, so it is copied in one go.
        self.need((lines.len() as f32 * size * 1.5 + 4.0).min(BOTTOM - MARGIN));
        self.shaded(indent, size, Style::Mono, &lines);
        self.gap(4.0);
    }

    fn heading(&mut self, title: &str) {
        // Never the last thing on a page: there is room for the title and for the tallest
        // block that starts a section, a task's title and facts.
        self.need(150.0);
        self.gap(12.0);
        self.text(MARGIN, self.y + 13.0, 13.0, Style::Bold, NAVY, title);
        self.rect(MARGIN, self.y + 19.0, INNER, 1.0, NAVY);
        self.y += 28.0;
    }

    fn header(&mut self, data: &ReportData) {
        self.rect(0.0, 0.0, WIDTH, 104.0, NAVY);
        // A crescent moon: a disc with another, the colour of the band, over part of it.
        for (x, y, r, color) in [(528.0, 50.0, 24.0, MOON), (540.0, 41.0, 21.0, NAVY)] {
            self.push(Op::Circle { x, y, r, color });
        }
        self.text(MARGIN, 44.0, 24.0, Style::Bold, WHITE, "sleepytoken");
        let night = format!("Night of {}", data.date);
        self.text(MARGIN, 66.0, 12.0, Style::Regular, WHITE, &night);
        let span = format!(
            "{} to {} · {}",
            data.start,
            data.end,
            count(data.agents.len(), "agent", "agents")
        );
        self.text(MARGIN, 85.0, 10.0, Style::Regular, MOON, &span);
        self.y = 124.0;
    }

    fn tiles(&mut self, data: &ReportData) {
        let tiles = [
            (data.done, "done", GREEN),
            (data.in_progress, "in progress", AMBER),
            (data.gave_up, "gave up", RED),
            (data.runs as usize, "runs", BLUE),
            (data.limits as usize, "limits hit", VIOLET),
        ];
        let w = (INNER - 4.0 * 8.0) / 5.0;
        for (i, (value, label, color)) in tiles.into_iter().enumerate() {
            let x = MARGIN + i as f32 * (w + 8.0);
            self.rect(x, self.y, w, 58.0, PALE);
            self.rect(x, self.y, w, 4.0, color);
            let value = value.to_string();
            self.text(x + 10.0, self.y + 33.0, 22.0, Style::Bold, color, &value);
            self.text(x + 10.0, self.y + 49.0, 9.0, Style::Regular, MUTED, label);
        }
        self.y += 66.0;
    }

    /// One horizontal bar with its name in front and its figures after, so no bar is told
    /// apart by its colour.
    fn bar(&mut self, name: &str, share: f32, value: &str, color: Color) {
        const NAME: f32 = 90.0;
        const VALUE: f32 = 100.0;
        let name = self.faces.clean(Style::Regular, name);
        let mut name_lines = self.faces.wrap(Style::Regular, 9.0, &name, NAME - 8.0);
        if name_lines.is_empty() {
            name_lines.push(String::new());
        }
        let height = (name_lines.len() as f32 * 12.0).max(14.0) + 4.0;
        self.need(height);
        for (i, line) in name_lines.iter().enumerate() {
            let y = self.y + 10.0 + i as f32 * 12.0;
            self.text(MARGIN, y, 9.0, Style::Regular, INK, line);
        }
        let full = INNER - NAME - VALUE;
        self.rect(MARGIN + NAME, self.y + 1.0, full, 12.0, PALE);
        if share > 0.0 {
            let w = (full * share.min(1.0)).max(2.0);
            self.rect(MARGIN + NAME, self.y + 1.0, w, 12.0, color);
        }
        let x = MARGIN + NAME + full + 8.0;
        self.text(x, self.y + 10.0, 9.0, Style::Regular, INK, value);
        self.y += height;
    }

    fn charts(&mut self, data: &ReportData) {
        self.heading("Task outcomes");
        if data.tasks.is_empty() {
            self.paragraph(0.0, 9.5, Style::Regular, MUTED, "No tasks tonight.");
        } else {
            let not_started = data
                .tasks
                .iter()
                .filter(|t| t.status == "not started")
                .count();
            for (name, n, color) in [
                ("Done", data.done, GREEN),
                ("In progress", data.in_progress, AMBER),
                ("Gave up", data.gave_up, RED),
                ("Not started", not_started, GREY),
            ] {
                let share = n as f32 / data.tasks.len() as f32;
                self.bar(name, share, &count(n, "task", "tasks"), color);
            }
        }

        self.heading("Time worked");
        let longest = data.agents.iter().map(|a| a.minutes).max().unwrap_or(0);
        if longest <= 0 {
            self.paragraph(
                0.0,
                9.5,
                Style::Regular,
                MUTED,
                "No agent did a minute of work.",
            );
            return;
        }
        for a in &data.agents {
            let value = format!(
                "{} min · {}",
                a.minutes,
                count(a.runs as usize, "run", "runs")
            );
            self.bar(&a.name, a.minutes as f32 / longest as f32, &value, BLUE);
        }
    }

    fn waiting(&mut self, data: &ReportData) {
        if data.waiting.is_empty() {
            return;
        }
        self.heading("Waiting on you");
        self.paragraph(
            0.0,
            9.5,
            Style::Regular,
            MUTED,
            "These tasks stopped at a decision an agent would not make alone. Answer it and the next night carries on.",
        );
        for w in &data.waiting {
            self.gap(6.0);
            self.need(60.0);
            self.rect(MARGIN, self.y + 2.0, 3.0, 26.0, AMBER);
            match w {
                Waiting::Question {
                    title,
                    folder,
                    id,
                    text,
                    answer_command,
                } => {
                    self.paragraph(10.0, 10.0, Style::Bold, INK, title);
                    self.paragraph(10.0, 8.0, Style::Mono, MUTED, folder);
                    self.paragraph(10.0, 9.5, Style::Regular, INK, &format!("{id} {text}"));
                    self.command(10.0, answer_command);
                }
                Waiting::Unreadable {
                    title,
                    folder,
                    error,
                } => {
                    self.paragraph(10.0, 10.0, Style::Bold, INK, title);
                    self.paragraph(10.0, 8.0, Style::Mono, MUTED, folder);
                    let text = format!(
                        "Its QUESTIONS.md cannot be read ({error}). Fix or delete it and the task goes on."
                    );
                    self.paragraph(10.0, 9.5, Style::Regular, INK, &text);
                }
            }
        }
    }

    fn guesses(&mut self, data: &ReportData) {
        if data.guesses.is_empty() {
            return;
        }
        self.heading("Guessed answers");
        self.paragraph(
            0.0,
            9.5,
            Style::Regular,
            MUTED,
            "Nothing in your notes, sessions or files backed these, so the agent decided on its own. Check them first.",
        );
        for group in &data.guesses {
            self.gap(6.0);
            self.need(48.0);
            self.paragraph(0.0, 10.0, Style::Bold, INK, &group.title);
            self.paragraph(0.0, 8.0, Style::Mono, MUTED, &group.grill);
            for (question, note) in &group.items {
                let line = if note.is_empty() {
                    format!("• {question}")
                } else {
                    format!("• {question} Would settle it: {note}")
                };
                self.paragraph(8.0, 9.5, Style::Regular, INK, &line);
            }
        }
    }

    fn agent_table(&mut self, agents: &[AgentRow]) {
        const COLUMNS: [(f32, &str); 5] = [
            (0.0, "Agent"),
            (110.0, "Runs"),
            (155.0, "Minutes"),
            (210.0, "Limits hit"),
            (275.0, "At the end"),
        ];
        self.heading("Agents");
        for (x, name) in COLUMNS {
            self.text(MARGIN + x, self.y + 9.0, 9.0, Style::Bold, MUTED, name);
        }
        self.y += 15.0;
        for a in agents {
            let cells = [
                a.name.clone(),
                a.runs.to_string(),
                a.minutes.to_string(),
                a.limits.to_string(),
                a.state.clone(),
            ];
            let wrapped: Vec<Vec<String>> = cells
                .iter()
                .enumerate()
                .map(|(i, cell)| {
                    let end = COLUMNS.get(i + 1).map_or(INNER, |c| c.0 - 6.0);
                    let cell = self.faces.clean(Style::Regular, cell);
                    self.faces
                        .wrap(Style::Regular, 9.0, &cell, end - COLUMNS[i].0)
                })
                .collect();
            let rows = wrapped.iter().map(Vec::len).max().unwrap_or(1);
            let height = rows as f32 * 12.0 + 4.0;
            self.need(height);
            self.rect(MARGIN, self.y, INNER, 0.5, PALE);
            for (i, lines) in wrapped.iter().enumerate() {
                for (row, line) in lines.iter().enumerate() {
                    let y = self.y + 11.0 + row as f32 * 12.0;
                    self.text(MARGIN + COLUMNS[i].0, y, 9.0, Style::Regular, INK, line);
                }
            }
            self.y += height;
        }
    }

    fn task(&mut self, number: usize, t: &TaskEntry) {
        const BADGE: f32 = 92.0;
        let color = match t.status {
            "done" => GREEN,
            "gave up" => RED,
            "not started" => GREY,
            _ => AMBER,
        };
        self.gap(10.0);
        self.need(90.0);
        let top = self.y;
        self.rect(MARGIN + INNER - BADGE, top, BADGE, 16.0, color);
        let status = t.status.to_uppercase();
        let width = self.faces.width(Style::Bold, 8.0, &status);
        let x = MARGIN + INNER - BADGE + (BADGE - width) / 2.0;
        self.text(x, top + 11.0, 8.0, Style::Bold, WHITE, &status);
        // The title wraps short of the badge.
        let title = self
            .faces
            .clean(Style::Bold, &format!("{number}. {}", t.title));
        for line in self
            .faces
            .wrap(Style::Bold, 11.5, &title, INNER - BADGE - 10.0)
        {
            self.need(16.0);
            self.text(MARGIN, self.y + 12.0, 11.5, Style::Bold, INK, &line);
            self.y += 16.0;
        }
        self.gap(3.0);

        let mut facts = Vec::new();
        if !t.why.is_empty() {
            facts.push(format!("Why: {}", t.why.replace('`', "")));
        }
        if !t.from.is_empty() {
            facts.push(format!("Came from: {}", t.from.join(", ")));
        }
        facts.push(format!("Folder: {}", t.folder));
        if let Some((branch, repo)) = &t.branch {
            facts.push(format!(
                "Branch: {branch} in {repo} (local only, nothing pushed)"
            ));
        }
        if !t.agents.is_empty() {
            facts.push(format!(
                "Worked on by: {} ({})",
                t.agents.join(", "),
                count(t.runs as usize, "run", "runs")
            ));
        }
        for fact in facts {
            self.paragraph(0.0, 9.0, Style::Regular, MUTED, &fact);
        }

        if let Some(summary) = &t.summary {
            self.gap(4.0);
            let lines: Vec<String> = summary
                .lines()
                .flat_map(|line| {
                    let plain = match line.strip_prefix('#') {
                        Some(heading) => heading.trim_start_matches('#').trim_start(),
                        None => line,
                    }
                    .replace("**", "");
                    let plain = self.faces.clean(Style::Regular, plain.trim_end());
                    self.faces.wrap(Style::Regular, 9.0, &plain, INNER - 12.0)
                })
                .collect();
            self.shaded(0.0, 9.0, Style::Regular, &lines);
        }

        self.gap(6.0);
        match &t.next {
            NextSteps::Branch {
                keep,
                resume,
                discard,
            } => {
                if cfg!(windows) {
                    self.paragraph(0.0, 8.5, Style::Regular, MUTED, POWERSHELL_NOTE);
                }
                let note = format!("Keep (then merge it yourself: {KEEP_NOTE}):");
                self.step(&note.replace('`', ""), keep);
                self.step("Continue:", resume);
                self.step("Discard:", discard);
                let note = DISCARD_NOTE.replace('`', "");
                self.paragraph(0.0, 8.0, Style::Regular, MUTED, &note);
            }
            NextSteps::Folder { resume, folder } => {
                self.paragraph(
                    0.0,
                    9.0,
                    Style::Regular,
                    INK,
                    "Keep: it is already in the folder.",
                );
                self.step("Continue:", resume);
                let discard = format!("Discard: delete {folder}");
                self.paragraph(0.0, 9.0, Style::Regular, INK, &discard);
            }
        }
    }

    /// A label and the command under it, together on a page.
    fn step(&mut self, label: &str, command: &str) {
        self.need(40.0);
        self.paragraph(0.0, 9.0, Style::Regular, INK, label);
        self.command(0.0, command);
    }

    fn page_numbers(&mut self) {
        let total = self.pages.len();
        for i in 0..total {
            let text = format!("{} / {total}", i + 1);
            let x = WIDTH - MARGIN - self.faces.width(Style::Regular, 8.0, &text);
            self.pages[i].push(Op::Text {
                x,
                y: HEIGHT - 26.0,
                size: 8.0,
                style: Style::Regular,
                color: MUTED,
                text,
            });
        }
    }
}

fn layout(data: &ReportData) -> Result<Vec<Vec<Op>>> {
    let mut page = Layout {
        faces: Faces::load()?,
        pages: vec![Vec::new()],
        y: MARGIN,
    };
    page.header(data);
    page.tiles(data);
    page.charts(data);
    page.waiting(data);
    page.guesses(data);
    page.agent_table(&data.agents);
    page.heading("Work");
    if data.tasks.is_empty() {
        let text = NOTHING_PICKED.trim().replace('`', "");
        page.paragraph(0.0, 10.0, Style::Regular, INK, &text);
    }
    for (n, task) in data.tasks.iter().enumerate() {
        page.task(n + 1, task);
    }
    page.page_numbers();
    Ok(page.pages)
}

fn fill((r, g, b): Color) -> Option<Fill> {
    Some(Fill {
        paint: rgb::Color::new(r, g, b).into(),
        ..Default::default()
    })
}

fn circle(x: f32, y: f32, r: f32) -> Option<krilla::geom::Path> {
    // How far the control points of a cubic sit to draw a quarter of a circle.
    let k = r * 0.5523;
    let mut path = PathBuilder::new();
    path.move_to(x + r, y);
    path.cubic_to(x + r, y + k, x + k, y + r, x, y + r);
    path.cubic_to(x - k, y + r, x - r, y + k, x - r, y);
    path.cubic_to(x - r, y - k, x - k, y - r, x, y - r);
    path.cubic_to(x + k, y - r, x + r, y - k, x + r, y);
    path.close();
    path.finish()
}

/// The report as the bytes of a PDF.
pub(crate) fn render(data: &ReportData) -> Result<Vec<u8>> {
    let pages = layout(data)?;
    let font = |bytes: &'static [u8]| {
        Font::new(Data::from(bytes), 0).context("a built-in font cannot be read")
    };
    let (regular, bold, mono) = (font(REGULAR)?, font(BOLD)?, font(MONO)?);
    let mut document = krilla::Document::new();
    document.set_metadata(Metadata::new().title(format!("sleepytoken · night of {}", data.date)));
    let settings = PageSettings::from_wh(WIDTH, HEIGHT).context("page size")?;
    for ops in pages {
        let mut page = document.start_page_with(settings.clone());
        let mut surface = page.surface();
        for op in ops {
            match op {
                Op::Text {
                    x,
                    y,
                    size,
                    style,
                    color,
                    text,
                } => {
                    let font = match style {
                        Style::Regular => &regular,
                        Style::Bold => &bold,
                        Style::Mono => &mono,
                    };
                    surface.set_fill(fill(color));
                    surface.draw_text(
                        Point::from_xy(x, y),
                        font.clone(),
                        size,
                        &text,
                        false,
                        TextDirection::Auto,
                    );
                }
                Op::Rect { x, y, w, h, color } => {
                    let mut path = PathBuilder::new();
                    path.push_rect(Rect::from_xywh(x, y, w, h).context("a rectangle")?);
                    surface.set_fill(fill(color));
                    surface.draw_path(&path.finish().context("a rectangle")?);
                }
                Op::Circle { x, y, r, color } => {
                    surface.set_fill(fill(color));
                    surface.draw_path(&circle(x, y, r).context("a circle")?);
                }
            }
        }
        surface.finish();
        page.finish();
    }
    document
        .finish()
        .map_err(|err| anyhow!("building the PDF: {err:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::{Guesses, ReportData};

    fn task(title: &str, status: &'static str) -> TaskEntry {
        TaskEntry {
            title: title.into(),
            status,
            why: "came up twice".into(),
            from: vec!["notes/ideas.md:2".into()],
            folder: "~/sleepytoken/2026-12-08/menu-bar".into(),
            branch: None,
            agents: vec!["claude".into()],
            runs: 2,
            summary: Some("Window opens.".into()),
            next: NextSteps::Folder {
                resume: "sleepytoken pin \"continue ~/menu-bar\"".into(),
                folder: "~/menu-bar".into(),
            },
        }
    }

    fn night(tasks: Vec<TaskEntry>) -> ReportData {
        ReportData {
            date: "2026-12-08".into(),
            start: "23:00".into(),
            end: "07:30".into(),
            runs: 4,
            limits: 1,
            done: tasks.iter().filter(|t| t.status == "done").count(),
            in_progress: 0,
            gave_up: 0,
            waiting: vec![],
            guesses: vec![],
            agents: vec![AgentRow {
                name: "claude".into(),
                runs: 4,
                minutes: 42,
                limits: 1,
                state: "had budget left".into(),
            }],
            tasks,
        }
    }

    /// All the text, in drawing order, with one space between pieces.
    fn words(pages: &[Vec<Op>]) -> String {
        let pieces: Vec<&str> = pages
            .iter()
            .flatten()
            .filter_map(|op| match op {
                Op::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        pieces
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn assert_inside_the_page(pages: &[Vec<Op>]) {
        let faces = Faces::load().unwrap();
        for op in pages.iter().flatten() {
            let (left, top, right, bottom) = match op {
                Op::Text {
                    x,
                    y,
                    size,
                    style,
                    text,
                    ..
                } => (*x, y - size, x + faces.width(*style, *size, text), *y),
                Op::Rect { x, y, w, h, .. } => (*x, *y, x + w, y + h),
                Op::Circle { x, y, r, .. } => (x - r, y - r, x + r, y + r),
            };
            assert!(
                left >= 0.0 && top >= 0.0 && right <= WIDTH + 0.5 && bottom <= HEIGHT,
                "{op:?}"
            );
        }
    }

    #[test]
    fn long_titles_paths_and_summaries_stay_on_the_page() {
        let mut long = task(&"a very long title ".repeat(30), "done");
        long.folder = format!("/{}", "unbroken-folder-name".repeat(30));
        long.summary = Some("a line of the summary\n".repeat(200));
        long.why = "x".repeat(900);
        long.next = NextSteps::Branch {
            keep: format!("git -C /{} log b", "deep/".repeat(60)),
            resume: format!("sleepytoken pin \"continue /{}\"", "a".repeat(400)),
            discard: "git worktree remove a && git branch -D b".into(),
        };
        let mut data = night(vec![long]);
        data.agents[0].name = "an-agent-with-a-very-long-name".repeat(4);
        data.agents[0].state = "stopped by stop condition ".repeat(12);
        let pages = layout(&data).unwrap();
        assert!(pages.len() > 2);
        assert_inside_the_page(&pages);
    }

    #[test]
    fn a_wrapped_command_reads_back_as_the_command() {
        let faces = Faces::load().unwrap();
        let command = format!("git -C /work/{} log sleepytoken/branch", "deep/".repeat(60));
        let (_, lines) = faces.command(&command, INNER);
        assert!(lines.len() > 1);
        let mark = if cfg!(windows) { '`' } else { '\\' };
        let joined: String = lines
            .iter()
            .map(|l| l.strip_suffix(mark).unwrap_or(l))
            .collect();
        assert_eq!(joined, command);
    }

    #[test]
    fn the_header_tiles_and_charts_carry_labels_and_values() {
        let data = night(vec![
            task("Menu bar moon", "done"),
            task("Haiku", "not started"),
        ]);
        let text = words(&layout(&data).unwrap());
        for expected in [
            "Night of 2026-12-08",
            "23:00 to 07:30 · 1 agent",
            "4 runs",
            "1 limits hit",
            "Task outcomes",
            "Done 1 task",
            "In progress 0 tasks",
            "Gave up 0 tasks",
            "Not started 1 task",
            "Time worked",
            "claude 42 min · 4 runs",
        ] {
            assert!(text.contains(expected), "{expected}: {text}");
        }
    }

    #[test]
    fn a_night_without_tasks_or_work_says_so_instead_of_drawing_charts() {
        let mut data = night(vec![]);
        data.agents[0].minutes = 0;
        let text = words(&layout(&data).unwrap());
        assert!(text.contains("No tasks tonight."), "{text}");
        assert!(text.contains("No agent did a minute of work."), "{text}");
        assert!(text.contains("Nothing was picked tonight."), "{text}");
        assert!(text.contains("sleepytoken pin"), "{text}");
    }

    #[test]
    fn every_fact_of_the_report_is_drawn() {
        let mut fix = task("Fix the login loop", "gave up");
        fix.branch = Some(("sleepytoken/fix".into(), "/work/app".into()));
        fix.next = NextSteps::Branch {
            keep: "git -C /work/app log sleepytoken/fix".into(),
            resume: "sleepytoken pin \"continue /n/fix\"".into(),
            discard: "git -C /work/app worktree remove /n/fix".into(),
        };
        let mut data = night(vec![fix]);
        data.waiting = vec![
            Waiting::Question {
                title: "Moon".into(),
                folder: "/n/moon".into(),
                id: "Q1".into(),
                text: "Pay for an account?".into(),
                answer_command: "sleepytoken answer /n/moon Q1 \"...\"".into(),
            },
            Waiting::Unreadable {
                title: "Sun".into(),
                folder: "/n/sun".into(),
                error: "line 3".into(),
            },
        ];
        data.guesses = vec![Guesses {
            title: "Moon".into(),
            grill: "/n/moon/GRILL.md".into(),
            items: vec![("Which stack?".into(), "ask".into())],
        }];
        let text = words(&layout(&data).unwrap());
        for expected in [
            "Q1 Pay for an account?",
            "sleepytoken answer /n/moon Q1 \"...\"",
            "cannot be read (line 3)",
            "/n/moon/GRILL.md",
            "Which stack? Would settle it: ask",
            "had budget left",
            "1. Fix the login loop",
            "GAVE UP",
            "Why: came up twice",
            "Came from: notes/ideas.md:2",
            "Folder: ~/sleepytoken/2026-12-08/menu-bar",
            "Branch: sleepytoken/fix in /work/app (local only, nothing pushed)",
            "Worked on by: claude (2 runs)",
            "Window opens.",
            "git -C /work/app log sleepytoken/fix",
            "sleepytoken pin \"continue /n/fix\"",
            "git -C /work/app worktree remove /n/fix",
        ] {
            assert!(text.contains(expected), "{expected}: {text}");
        }
    }

    #[test]
    fn text_of_any_script_still_renders() {
        let data = night(vec![task(
            "Ünïcode Ελληνικά Жук 🚀 漢字 👩\u{200d}💻",
            "done",
        )]);
        let text = words(&layout(&data).unwrap());
        assert!(text.contains("Ünïcode Ελληνικά Жук"), "{text}");
        assert!(!text.contains('🚀') && !text.contains('漢'), "{text}");
        assert!(render(&data).unwrap().starts_with(b"%PDF"));
    }

    #[test]
    fn no_section_title_is_left_at_the_foot_of_a_page() {
        // More agents push the "Work" title down the page, one row at a time.
        for extra in 0..60 {
            let mut data = night(vec![task("Menu bar moon", "done")]);
            for i in 0..extra {
                data.agents.push(AgentRow {
                    name: format!("agent-{i}"),
                    runs: 0,
                    minutes: 0,
                    limits: 0,
                    state: "had budget left".into(),
                });
            }
            let pages = layout(&data).unwrap();
            let page_of = |wanted: &str| {
                pages.iter().position(|ops| {
                    ops.iter()
                        .any(|op| matches!(op, Op::Text { text, .. } if text == wanted))
                })
            };
            assert_eq!(
                page_of("Work"),
                page_of("1. Menu bar moon"),
                "{extra} agents"
            );
        }
    }
}
