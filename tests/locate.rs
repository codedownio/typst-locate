use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAIN: &str = "= A heading

Hello *bold* world, this is a long sentence that should wrap onto a second line of the page so we can see more than one box.

$ x^2 $

#include \"chapter.typ\"

#pagebreak()
Page two, with ünïcödé 🎉 and more.
#link(\"https://example.com\")[linked]
";

const CHAPTER: &str = "Chapter text.\n";

struct Doc {
    dir: PathBuf,
    work: PathBuf,
}

impl Doc {
    fn new(name: &str) -> Doc {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = fs::remove_dir_all(&root);
        let (dir, work) = (root.join("doc"), root.join("work"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(work.join("src")).unwrap();
        fs::write(dir.join("main.typ"), "stale disk copy\n").unwrap();
        fs::write(work.join("src/main.typ"), MAIN).unwrap();
        fs::write(dir.join("chapter.typ"), CHAPTER).unwrap();
        Doc { dir, work }
    }

    fn entry(&self) -> PathBuf {
        self.work.join("src/main.typ")
    }

    fn query(&self, vars: &[(&str, String)]) -> String {
        let result = self.work.join("result");
        let _ = fs::remove_file(&result);
        let status = Command::new(env!("CARGO_BIN_EXE_typst-locate"))
            .current_dir(&self.dir)
            .env_clear()
            .env("RENDER_DOCUMENT", self.dir.join("main.typ"))
            .env("RENDER_WORK", &self.work)
            .env("RENDER_FORMAT", "svg")
            .env("RENDER_RESULT", &result)
            .envs(vars.iter().map(|(k, v)| (k, v)))
            .args(["--ignore-system-fonts"])
            .status()
            .unwrap();
        assert!(status.success());
        fs::read_to_string(result).unwrap()
    }

    fn forward(&self, source: &Path, line: usize, column: usize) -> Vec<(usize, [f64; 4])> {
        self.forward_in("svg", source, line, column)
    }

    fn forward_in(
        &self,
        format: &str,
        source: &Path,
        line: usize,
        column: usize,
    ) -> Vec<(usize, [f64; 4])> {
        self.query(&[
            ("RENDER_FORMAT", format.into()),
            ("RENDER_QUERY", "forward".into()),
            ("RENDER_SOURCE", source.display().to_string()),
            ("RENDER_LINE", line.to_string()),
            ("RENDER_COLUMN", column.to_string()),
        ])
        .lines()
        .map(|line| {
            let fields: Vec<&str> = line.split(' ').collect();
            let n = |i: usize| fields[i].parse::<f64>().unwrap();
            (fields[0].parse().unwrap(), [n(1), n(2), n(3), n(4)])
        })
        .collect()
    }

    fn inverse(&self, page: usize, x: f64, y: f64) -> String {
        self.inverse_in("svg", page, x, y)
    }

    fn inverse_in(&self, format: &str, page: usize, x: f64, y: f64) -> String {
        self.query(&[
            ("RENDER_FORMAT", format.into()),
            ("RENDER_QUERY", "inverse".into()),
            ("RENDER_PAGE", page.to_string()),
            ("RENDER_X", x.to_string()),
            ("RENDER_Y", y.to_string()),
        ])
    }
}

fn centre([left, top, width, height]: [f64; 4]) -> (f64, f64) {
    (left + width / 2.0, top + height / 2.0)
}

// The word's box and the caret's
fn word_and_caret(boxes: &[(usize, [f64; 4])]) -> (usize, [f64; 4], [f64; 4]) {
    match boxes {
        [(page, word), (caret_page, caret)]
            if page == caret_page && word[2] > 0.0 && caret[2] == 0.0 =>
        {
            (*page, *word, *caret)
        }
        _ => panic!("expected a word and a caret, got {boxes:?}"),
    }
}

fn column(answer: &str) -> usize {
    answer.split(' ').nth(1).unwrap().parse().unwrap()
}

#[test]
fn a_word_maps_to_its_box_and_back() {
    let doc = Doc::new("word");

    let (page, word, caret) = word_and_caret(&doc.forward(&doc.entry(), 3, 9));
    let (_, before, _) = word_and_caret(&doc.forward(&doc.entry(), 3, 3));
    assert_eq!(page, 1);
    assert!(word[0] > before[0] + before[2]);
    assert!(word[0] < caret[0] && caret[0] < word[0] + word[2]);

    let (x, y) = centre(word);
    let answer = doc.inverse(1, x, y);
    let (line, rest) = answer.trim_end().split_once(' ').unwrap();
    let (_, file) = rest.split_once(' ').unwrap();
    assert_eq!(line, "3");
    assert!((8..=12).contains(&column(&answer)), "{answer}");
    assert_eq!(
        Path::new(file).canonicalize().unwrap(),
        doc.entry().canonicalize().unwrap()
    );
}

#[test]
fn the_caret_after_a_word_is_at_its_right_edge() {
    let doc = Doc::new("word-end");

    let (_, word, caret) = word_and_caret(&doc.forward(&doc.entry(), 3, 6));
    assert!(
        (caret[0] - (word[0] + word[2])).abs() < 0.01,
        "{word:?} {caret:?}"
    );
}

#[test]
fn a_word_on_a_wrapped_line_is_found_there() {
    let doc = Doc::new("wrapped");

    let (_, first, _) = word_and_caret(&doc.forward(&doc.entry(), 3, 3));
    let (_, wrapped, _) = word_and_caret(&doc.forward(&doc.entry(), 3, 112));
    assert!(wrapped[1] > first[1] + first[3] / 2.0);

    let (x, y) = centre(wrapped);
    assert!((109..=116).contains(&column(&doc.inverse(1, x, y))));
}

#[test]
fn columns_count_utf16_units() {
    let doc = Doc::new("utf16");

    let (page, word, _) = word_and_caret(&doc.forward(&doc.entry(), 10, 33));
    assert_eq!(page, 2);

    let (x, y) = centre(word);
    let answer = doc.inverse(2, x, y);
    assert!(answer.starts_with("10 "), "{answer}");
    assert!((31..=36).contains(&column(&answer)), "{answer}");
}

#[test]
fn link_text_maps_to_its_source() {
    let doc = Doc::new("link");

    let (page, word, _) = word_and_caret(&doc.forward(&doc.entry(), 11, 33));

    let (x, y) = centre(word);
    let answer = doc.inverse(page, x, y);
    assert!(answer.starts_with("11 "), "{answer}");
    assert!((30..=36).contains(&column(&answer)), "{answer}");
}

#[test]
fn png_answers_are_in_pixels() {
    let doc = Doc::new("png");

    let (_, points, _) = word_and_caret(&doc.forward(&doc.entry(), 3, 9));
    let (_, pixels, _) = word_and_caret(&doc.forward_in("png", &doc.entry(), 3, 9));
    for (pt, px) in points.iter().zip(pixels) {
        assert!((pt * 2.0 - px).abs() < 0.01, "{points:?} {pixels:?}");
    }

    let (x, y) = centre(pixels);
    assert!(doc.inverse_in("png", 1, x, y).starts_with("3 "));
}

#[test]
fn included_files_map_both_ways() {
    let doc = Doc::new("include");

    let (page, word, _) = word_and_caret(&doc.forward(&doc.dir.join("chapter.typ"), 1, 3));

    let (x, y) = centre(word);
    let answer = doc.inverse(page, x, y);
    assert!(answer.starts_with("1 "), "{answer}");
    assert!(answer.trim_end().ends_with("chapter.typ"), "{answer}");
}

#[test]
fn no_answer_away_from_text() {
    let doc = Doc::new("nothing");

    assert_eq!(doc.forward(&doc.entry(), 2, 1), vec![]);
    assert_eq!(
        doc.forward(Path::new("/nonexistent/file.typ"), 1, 1),
        vec![]
    );
    assert_eq!(doc.inverse(1, 500.0, 800.0), "");
    assert_eq!(doc.inverse(9, 100.0, 100.0), "");
}

#[test]
fn reports_the_typst_it_is_built_with() {
    let output = Command::new(env!("CARGO_BIN_EXE_typst-locate"))
        .arg("--typst-version")
        .output()
        .unwrap();
    assert!(output.status.success());

    let manifest =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let pinned = manifest
        .lines()
        .find_map(|line| line.strip_prefix("typst = \"=")?.strip_suffix('"'))
        .unwrap();
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{pinned}\n")
    );
}
