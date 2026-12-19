//! Terminal presentation shared by the CLI commands. Machine output bypasses this module.
mod views;
use console::{Style, Term, measure_text_width as width};
use std::{
    env,
    io::{self, IsTerminal, Write},
    path::Path,
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Default)]
pub enum Tone {
    #[default]
    Plain,
    Strong,
    Muted,
    Accent,
    Good,
    Warn,
    Bad,
}
impl Tone {
    fn paint(self, text: &str, color: bool) -> String {
        if !color {
            return text.into();
        }
        let style = match self {
            Self::Plain => return text.into(),
            Self::Strong => Style::new().bold(),
            Self::Muted => Style::new().dim(),
            Self::Accent => Style::new().cyan(),
            Self::Good => Style::new().green(),
            Self::Warn => Style::new().yellow(),
            Self::Bad => Style::new().red(),
        };
        style.apply_to(text).force_styling(true).to_string()
    }
}
pub struct Cell {
    text: String,
    tone: Tone,
}
impl Cell {
    pub fn new(s: impl AsRef<str>, tone: Tone) -> Self {
        Self {
            text: clean(s.as_ref()),
            tone,
        }
    }
}
pub(crate) fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
pub fn path_label(p: &Path) -> String {
    if let Some(home) = env::var_os("HOME").filter(|h| !h.is_empty())
        && let Ok(rest) = p.strip_prefix(home)
    {
        return Path::new("~").join(rest).display().to_string();
    }
    p.display().to_string()
}

// Wrap between words when possible. Paths, identifiers and digests may have no spaces.
pub(crate) fn wrap(text: &str, limit: usize) -> Vec<String> {
    let limit = limit.max(1);
    let mut lines = Vec::new();
    let mut start = 0;
    let mut used = 0;
    let mut breakpoint = None;
    for (i, g) in text.grapheme_indices(true) {
        let w = width(g);
        if used + w > limit && i > start {
            if g == " " {
                lines.push(text[start..i].trim_end().to_owned());
                start = i + 1;
                used = 0;
                breakpoint = None;
                continue;
            }
            if let Some((end, occupied)) = breakpoint.take() {
                lines.push(text[start..end].trim_end().to_owned());
                start = end;
                used -= occupied;
            }
            if used + w > limit && i > start {
                lines.push(text[start..i].to_owned());
                start = i;
                used = 0;
            }
        }
        used += w;
        if g == " " || g == "/" {
            breakpoint = Some((i + g.len(), used));
        }
    }
    if start < text.len() || lines.is_empty() {
        lines.push(text[start..].to_owned());
    }
    lines
}
pub struct Screen<'a> {
    out: &'a mut dyn Write,
    cols: usize,
    color: bool,
}
impl<'a> Screen<'a> {
    pub fn new(out: &'a mut dyn Write, stderr: bool) -> Self {
        let (term, tty) = if stderr {
            (Term::stderr(), io::stderr().is_terminal())
        } else {
            (Term::stdout(), io::stdout().is_terminal())
        };
        let cols = term
            .size_checked()
            .map(|(_, w)| usize::from(w))
            .filter(|w| *w > 0)
            .or_else(|| env::var("COLUMNS").ok()?.parse().ok())
            .unwrap_or(80)
            .clamp(1, 160);
        let color = tty
            && env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
            && env::var_os("TERM").is_none_or(|v| v != "dumb");
        Self { out, cols, color }
    }
    pub fn gap(&mut self) -> io::Result<()> {
        writeln!(self.out)
    }
    pub fn heading(&mut self, title: &str, note: &str) -> io::Result<()> {
        self.gap()?;
        let title = clean(title);
        let note = clean(note);
        if note.is_empty() || width(&title) + width(&note) + 4 > self.cols {
            self.line(&title, Tone::Strong)?;
            if !note.is_empty() {
                self.line(&note, Tone::Muted)?;
            }
        } else {
            writeln!(
                self.out,
                "  {}  {}",
                Tone::Strong.paint(&title, self.color),
                Tone::Muted.paint(&note, self.color)
            )?;
        }
        self.gap()
    }
    pub fn line(&mut self, text: &str, tone: Tone) -> io::Result<()> {
        for line in wrap(&clean(text), self.cols.saturating_sub(2)) {
            writeln!(self.out, "  {}", tone.paint(&line, self.color))?;
        }
        Ok(())
    }
    pub fn section(&mut self, name: &str) -> io::Result<()> {
        self.gap()?;
        self.line(name, Tone::Strong)
    }
    pub fn field(&mut self, key: &str, value: &str, tone: Tone) -> io::Result<()> {
        self.pair(key, value, tone, 10, Tone::Muted)
    }
    fn pair(
        &mut self,
        key: &str,
        value: &str,
        tone: Tone,
        min_width: usize,
        key_tone: Tone,
    ) -> io::Result<()> {
        let key = clean(key);
        let key = key.as_str();
        let label_width = width(key).max(min_width);
        let start = 2 + label_width + 2;
        let intact = width(value) > self.cols.saturating_sub(start)
            && width(value) <= self.cols.saturating_sub(2)
            && !value.contains(char::is_whitespace);
        if self.cols < start + 8 || intact {
            self.line(key, Tone::Muted)?;
            return self.line(value, tone);
        }
        for (i, line) in wrap(&clean(value), self.cols - start).iter().enumerate() {
            let label = if i == 0 { key } else { "" };
            write!(
                self.out,
                "  {}{}",
                key_tone.paint(label, self.color),
                " ".repeat(label_width - width(label) + 2)
            )?;
            writeln!(self.out, "{}", tone.paint(line, self.color))?;
        }
        Ok(())
    }
    /// Use labeled records when the minimum readable column widths no longer fit.
    pub fn table<const N: usize>(
        &mut self,
        headers: [(&str, usize); N],
        rows: &[[Cell; N]],
    ) -> io::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let gap = 2;
        let budget = self.cols.saturating_sub(2 + gap * (N - 1));
        let mut sizes = headers.map(|(label, _)| width(label));
        for row in rows {
            for (i, c) in row.iter().enumerate() {
                sizes[i] = sizes[i].max(width(&c.text));
            }
        }
        let minima: [usize; N] =
            std::array::from_fn(|i| sizes[i].min(headers[i].1.max(width(headers[i].0))));
        if minima.iter().sum::<usize>() > budget {
            let labels = headers
                .iter()
                .skip(1)
                .map(|(label, _)| width(label))
                .max()
                .unwrap_or(0);
            for (index, row) in rows.iter().enumerate() {
                if index > 0 {
                    self.gap()?
                }
                self.line(&row[0].text, Tone::Strong)?;
                for (i, c) in row.iter().enumerate().skip(1) {
                    self.pair(headers[i].0, &c.text, c.tone, labels, Tone::Muted)?;
                }
            }
            return Ok(());
        }
        // A huge pasted field must not make allocation or layout depend on its total length.
        for size in &mut sizes {
            *size = (*size).min(budget);
        }
        while sizes.iter().sum::<usize>() > budget {
            let i = (0..N).max_by_key(|i| sizes[*i] - minima[*i]).unwrap();
            sizes[i] -= 1;
        }
        let names = headers.map(|(label, _)| Cell::new(label.to_uppercase(), Tone::Muted));
        self.row(&names, &sizes)?;
        self.line(
            &"─".repeat(sizes.iter().sum::<usize>() + gap * (N - 1)),
            Tone::Muted,
        )?;
        for row in rows {
            self.row(row, &sizes)?;
        }
        Ok(())
    }
    fn row<const N: usize>(&mut self, row: &[Cell; N], sizes: &[usize; N]) -> io::Result<()> {
        let lines: [Vec<String>; N] = std::array::from_fn(|i| wrap(&row[i].text, sizes[i]));
        let height = lines.iter().map(Vec::len).max().unwrap_or(0);
        for y in 0..height {
            write!(self.out, "  ")?;
            let last = lines
                .iter()
                .rposition(|l| l.get(y).is_some_and(|s| !s.is_empty()))
                .unwrap_or(0);
            for i in 0..=last {
                let text = lines[i].get(y).map(String::as_str).unwrap_or("");
                write!(self.out, "{}", row[i].tone.paint(text, self.color))?;
                if i < last {
                    write!(
                        self.out,
                        "{}",
                        " ".repeat(sizes[i].saturating_sub(width(text)) + 2)
                    )?;
                }
            }
            writeln!(self.out)?;
        }
        Ok(())
    }
}

pub fn root_help(screen: &mut Screen<'_>, command: &clap::Command) -> io::Result<()> {
    screen.heading("lift", env!("CARGO_PKG_VERSION"))?;
    screen.line("Build and inspect iOS releases on this Mac.", Tone::Plain)?;
    screen.line(
        "lift                      Open the terminal workspace.",
        Tone::Accent,
    )?;
    screen.line(
        "lift help [command]       Show commands and options.",
        Tone::Plain,
    )?;
    screen.line("lift <command> [options]", Tone::Accent)?;
    for (section, names) in [
        ("Workspace", &["tui", "projects", "runs"][..]),
        ("Setup", &["init", "import", "doctor"][..]),
        (
            "Releases",
            &["testflight", "status", "cancel", "inspect", "verify"][..],
        ),
    ] {
        screen.section(section)?;
        for name in names {
            let sub = command
                .find_subcommand(name)
                .expect("registered CLI command");
            screen.pair(
                name,
                &sub.get_about().unwrap().to_string(),
                Tone::Plain,
                13,
                Tone::Accent,
            )?;
        }
    }
    screen.section("Options")?;
    for (flag, detail) in [
        ("--project", "Select a checkout path or project ID."),
        ("--json", "Emit machine-readable JSON."),
        ("--human", "Keep the terminal layout in a pipe."),
        ("-h, --help", "Show help for any command."),
        ("-V, --version", "Show the installed version."),
    ] {
        screen.pair(flag, detail, Tone::Plain, 13, Tone::Accent)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn narrow_tables_keep_all_values_and_respect_display_width() {
        let mut bytes = vec![];
        let mut s = Screen {
            out: &mut bytes,
            cols: 24,
            color: false,
        };
        s.table(
            [("Project", 14), ("Bundle ID", 18)],
            &[[
                Cell::new("東京 👩‍💻", Tone::Strong),
                Cell::new("com.example.verylongidentifier", Tone::Plain),
            ]],
        )
        .unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("東京 👩‍💻") && text.contains("Bundle ID"));
        assert!(text.lines().all(|l| width(l) <= 24));
        assert_eq!(wrap("a/長長長長", 5).concat(), "a/長長長長");
        assert_eq!(wrap("a bcd ef", 5), ["a bcd", "ef"]);
    }
    #[test]
    fn manifest_text_cannot_insert_control_sequences_into_tables() {
        let cell = Cell::new("Echo\x1b[2J\r\nmore", Tone::Strong);
        assert_eq!(cell.text, "Echo [2J  more");
    }
}
