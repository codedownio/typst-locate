use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, ExitCode};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use typst::diag::{FileError, FileResult, PackageError};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::layout::{Abs, Frame, FrameItem, Point, Transform};
use typst::syntax::{
    FileId, LinkedNode, RootedPath, Side, Source, Span, SyntaxKind, VirtualPath, VirtualRoot,
};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};
use typst_ide::{IdeWorld, Jump, jump_from_click_in_frame};
use typst_kit::fonts::{self, FontStore};
use typst_layout::PagedDocument;

// The id `typst compile -` gives its input
static STDIN_ID: LazyLock<FileId> = LazyLock::new(|| {
    FileId::unique(RootedPath::new(VirtualRoot::Project, VirtualPath::new("<stdin>").unwrap()))
});

const USAGE: &str = "usage: typst-locate [--root DIR] [--package-path DIR] [--package-cache-path DIR] [--font-path DIR]... [--ignore-system-fonts] [--ppi N]
       typst-locate --version
       typst-locate --typst-version

Answers a RENDER_QUERY from lsp-export-server for a document rendered with `typst compile -`.";

struct Args {
    root: PathBuf,
    package_path: Option<PathBuf>,
    package_cache_path: Option<PathBuf>,
    font_paths: Vec<PathBuf>,
    ignore_system_fonts: bool,
    ppi: f64,
}

impl Args {
    fn parse() -> Result<Args, String> {
        let mut args = Args {
            root: env::var_os("TYPST_ROOT").map_or_else(|| PathBuf::from("."), PathBuf::from),
            package_path: env::var_os("TYPST_PACKAGE_PATH").map(PathBuf::from),
            package_cache_path: env::var_os("TYPST_PACKAGE_CACHE_PATH").map(PathBuf::from),
            font_paths: env::var_os("TYPST_FONT_PATHS")
                .map(|paths| env::split_paths(&paths).collect())
                .unwrap_or_default(),
            ignore_system_fonts: false,
            ppi: 144.0,
        };
        let mut argv = env::args_os().skip(1);
        while let Some(arg) = argv.next() {
            let mut value = || {
                argv.next()
                    .map(PathBuf::from)
                    .ok_or(format!("{} needs a value", arg.display()))
            };
            match arg.to_str() {
                Some("--root") => args.root = value()?,
                Some("--package-path") => args.package_path = Some(value()?),
                Some("--package-cache-path") => args.package_cache_path = Some(value()?),
                Some("--font-path") => args.font_paths.extend(env::split_paths(&value()?)),
                Some("--ignore-system-fonts") => args.ignore_system_fonts = true,
                Some("--ppi") => {
                    args.ppi = value()?
                        .to_str()
                        .and_then(|v| v.parse().ok())
                        .ok_or("--ppi needs a number")?
                }
                Some("--version") => {
                    println!("{}", env!("TYPST_LOCATE_VERSION"));
                    process::exit(0)
                }
                Some("--typst-version") => {
                    println!("{}", env!("TYPST_VERSION"));
                    process::exit(0)
                }
                Some("-h" | "--help") => return Err(USAGE.into()),
                _ => return Err(format!("unknown argument {}\n\n{USAGE}", arg.display())),
            }
        }
        Ok(args)
    }
}

struct LocateWorld {
    root: PathBuf,
    entry: PathBuf,
    package_dirs: Vec<PathBuf>,
    library: LazyHash<Library>,
    fonts: FontStore,
    sources: Mutex<HashMap<FileId, FileResult<Source>>>,
    files: Mutex<HashMap<FileId, FileResult<Bytes>>>,
    now: i64,
}

impl LocateWorld {
    fn new(args: Args, entry: PathBuf) -> Result<LocateWorld, String> {
        let root = args
            .root
            .canonicalize()
            .map_err(|e| format!("root {}: {e}", args.root.display()))?;
        let package_dirs = [
            args.package_path
                .or_else(|| dirs::data_dir().map(|d| d.join("typst/packages"))),
            args.package_cache_path
                .or_else(|| dirs::cache_dir().map(|d| d.join("typst/packages"))),
        ];
        // In the order `typst compile` adds them, since the font book's indices follow it
        let mut fonts = FontStore::new();
        if !args.ignore_system_fonts {
            fonts.extend(fonts::system());
        }
        fonts.extend(fonts::embedded());
        for path in &args.font_paths {
            fonts.extend(fonts::scan(path));
        }
        let now = env::var("SOURCE_DATE_EPOCH")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64)
            });
        Ok(LocateWorld {
            root,
            entry,
            package_dirs: package_dirs.into_iter().flatten().collect(),
            library: LazyHash::new(Library::default()),
            fonts,
            sources: Mutex::new(HashMap::new()),
            files: Mutex::new(HashMap::new()),
            now,
        })
    }

    fn path(&self, id: FileId) -> FileResult<PathBuf> {
        if id == *STDIN_ID {
            return Ok(self.entry.clone());
        }
        let root = match id.root() {
            VirtualRoot::Project => self.root.clone(),
            VirtualRoot::Package(spec) => self
                .package_dirs
                .iter()
                .map(|dir| {
                    dir.join(spec.namespace.as_str())
                        .join(spec.name.as_str())
                        .join(spec.version.to_string())
                })
                .find(|dir| dir.is_dir())
                .ok_or_else(|| FileError::Package(PackageError::NotFound(spec.clone())))?,
        };
        id.vpath().realize(&root).map_err(|_| FileError::AccessDenied)
    }

    fn read(&self, id: FileId) -> FileResult<Vec<u8>> {
        let path = self.path(id)?;
        match fs::metadata(&path) {
            Ok(meta) if meta.is_dir() => Err(FileError::IsDirectory),
            _ => fs::read(&path).map_err(|e| FileError::from_io(e, &path)),
        }
    }

    // The id the render gave the file at this path, when it is the entry or under the root
    fn id_of(&self, path: &Path) -> Option<FileId> {
        let path = path.canonicalize().ok()?;
        if self.entry.canonicalize().ok().as_ref() == Some(&path) {
            return Some(*STDIN_ID);
        }
        let vpath = VirtualPath::virtualize(&self.root, &path).ok()?;
        Some(RootedPath::new(VirtualRoot::Project, vpath).intern())
    }
}

impl World for LocateWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        self.fonts.book()
    }

    fn main(&self) -> FileId {
        *STDIN_ID
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        let mut sources = self.sources.lock().unwrap();
        sources
            .entry(id)
            .or_insert_with(|| {
                let bytes = self.read(id)?;
                let text =
                    std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))?;
                Ok(Source::new(id, text.into()))
            })
            .clone()
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        let mut files = self.files.lock().unwrap();
        files
            .entry(id)
            .or_insert_with(|| self.read(id).map(Bytes::new))
            .clone()
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.font(index)
    }

    fn today(&self, offset: Option<Duration>) -> Option<Datetime> {
        let offset = offset.map_or(0, |offset| offset.seconds() as i64);
        let days = (self.now + offset).div_euclid(86400);
        let (year, month, day) = civil_from_days(days);
        Datetime::from_ymd(year, month, day)
    }
}

impl IdeWorld for LocateWorld {
    fn upcast(&self) -> &dyn World {
        self
    }
}

// Howard Hinnant's days-to-date
fn civil_from_days(days: i64) -> (i32, u8, u8) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year as i32, month as u8, day as u8)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("typst-locate: {err}");
            ExitCode::FAILURE
        }
    }
}

fn var(name: &str) -> Result<String, String> {
    env::var(name).map_err(|_| format!("{name} is not set"))
}

fn number<T: std::str::FromStr>(name: &str) -> Result<T, String> {
    var(name)?
        .parse()
        .map_err(|_| format!("{name} is not a number"))
}

fn run() -> Result<(), String> {
    let args = Args::parse()?;
    let result = PathBuf::from(var("RENDER_RESULT")?);
    // Points for PDF and SVG, pixels for PNG
    let scale = match env::var("RENDER_FORMAT").as_deref() {
        Ok("html") => return fs::write(&result, "").map_err(|e| e.to_string()),
        Ok("png") => args.ppi / 72.0,
        _ => 1.0,
    };
    let document = PathBuf::from(var("RENDER_DOCUMENT")?);
    let name = document
        .file_name()
        .ok_or("RENDER_DOCUMENT has no file name")?;
    let world = LocateWorld::new(
        args,
        PathBuf::from(var("RENDER_WORK")?).join("src").join(name),
    )?;

    let document = typst::compile::<PagedDocument>(&world)
        .output
        .map_err(|errors| {
            let messages: Vec<&str> = errors.iter().map(|e| e.message.as_str()).collect();
            format!("compiling failed: {}", messages.join("; "))
        })?;

    let answer = match var("RENDER_QUERY")?.as_str() {
        "forward" => forward(
            &world,
            &document,
            Path::new(&var("RENDER_SOURCE")?),
            number("RENDER_LINE")?,
            number("RENDER_COLUMN")?,
            scale,
        ),
        "inverse" => {
            let (x, y): (f64, f64) = (number("RENDER_X")?, number("RENDER_Y")?);
            inverse(
                &world,
                &document,
                number("RENDER_PAGE")?,
                x / scale,
                y / scale,
            )
        }
        query => return Err(format!("unknown RENDER_QUERY {query}")),
    };
    fs::write(&result, answer.unwrap_or_default()).map_err(|e| format!("{}: {e}", result.display()))
}

// The word at the position, when there is one, then the position as a zero-width box, each as a
// "page left top width height" line, on the first page its text appears
fn forward(
    world: &LocateWorld,
    document: &PagedDocument,
    path: &Path,
    line: usize,
    column: usize,
    scale: f64,
) -> Option<String> {
    let source = world.source(world.id_of(path)?).ok()?;
    let start = source.lines().line_to_byte(line.checked_sub(1)?)?;
    let cursor = utf16_column_to_byte(source.text(), start, column.checked_sub(1)?);

    let is_text =
        |node: &LinkedNode| matches!(node.kind(), SyntaxKind::Text | SyntaxKind::MathText);
    let root = LinkedNode::new(source.root());
    let node = root
        .leaf_at(cursor, Side::Before)
        .filter(is_text)
        .or_else(|| root.leaf_at(cursor, Side::After).filter(is_text))?;
    let offset = cursor.saturating_sub(node.offset());

    let (page, glyphs) = document
        .pages()
        .iter()
        .enumerate()
        .find_map(|(index, page)| {
            let mut glyphs = Vec::new();
            collect_glyphs(
                &page.frame,
                Transform::identity(),
                node.span(),
                &mut 0,
                &mut glyphs,
            );
            (!glyphs.is_empty()).then_some((index + 1, glyphs))
        })?;

    let at = glyphs
        .iter()
        .position(|g| g.start <= offset && offset < g.end)
        .or_else(|| glyphs.iter().rposition(|g| g.end <= offset))
        .unwrap_or(0);
    let g = &glyphs[at];
    let x = match offset {
        o if o <= g.start => g.left,
        o if o >= g.end => g.right,
        o => g.left + (g.right - g.left) * ((o - g.start) as f64 / (g.end - g.start) as f64),
    };

    let in_word = |i: usize| !glyphs[i].space && glyphs[i].item == g.item;
    let word = match g.space {
        false => Some(at),
        true => at
            .checked_sub(1)
            .filter(|&i| offset == g.start && in_word(i)),
    };
    let mut answer = String::new();
    if let Some(i) = word {
        let first = (0..=i)
            .rev()
            .take_while(|&j| in_word(j))
            .last()
            .unwrap_or(i);
        let last = (i..glyphs.len())
            .take_while(|&j| in_word(j))
            .last()
            .unwrap_or(i);
        let [left, top, width, height] = bounds(
            g.ts,
            glyphs[first].left,
            glyphs[last].right,
            g.top,
            g.bottom,
        )
        .map(|v| v * scale);
        answer += &format!("{page} {left:.3} {top:.3} {width:.3} {height:.3}\n");
    }
    let [left, top, _, height] = bounds(g.ts, x, x, g.top, g.bottom).map(|v| v * scale);
    answer += &format!("{page} {left:.3} {top:.3} 0.000 {height:.3}\n");
    Some(answer)
}

// A glyph set from the text node being located, in its text item's coordinates
struct Glyph {
    ts: Transform,
    item: usize,
    left: Abs,
    right: Abs,
    top: Abs,
    bottom: Abs,
    start: usize,
    end: usize,
    space: bool,
}

fn collect_glyphs(
    frame: &Frame,
    ts: Transform,
    span: Span,
    items: &mut usize,
    glyphs: &mut Vec<Glyph>,
) {
    for (pos, item) in frame.items() {
        match item {
            FrameItem::Group(group) => {
                let ts = ts
                    .pre_concat(Transform::translate(pos.x, pos.y))
                    .pre_concat(group.transform);
                collect_glyphs(&group.frame, ts, span, items, glyphs);
            }
            FrameItem::Text(text) => {
                *items += 1;
                let metrics = text.font.metrics();
                let mut x = pos.x;
                for glyph in &text.glyphs {
                    let advance = glyph.x_advance.at(text.size);
                    if glyph.span.0 == span {
                        let start = usize::from(glyph.span.1);
                        glyphs.push(Glyph {
                            ts,
                            item: *items,
                            left: x,
                            right: x + advance,
                            top: pos.y - metrics.ascender.at(text.size),
                            bottom: pos.y - metrics.descender.at(text.size),
                            start,
                            end: start + glyph.range().len(),
                            space: text.text[glyph.range()].chars().all(char::is_whitespace),
                        });
                    }
                    x += advance;
                }
            }
            _ => {}
        }
    }
}

// The page box around a rectangle in a text item's coordinates
fn bounds(ts: Transform, left: Abs, right: Abs, top: Abs, bottom: Abs) -> [f64; 4] {
    let corners = [(left, top), (right, top), (left, bottom), (right, bottom)]
        .map(|(x, y)| Point::new(x, y).transform(ts));
    let min = |f: fn(&Point) -> Abs| corners.iter().map(f).fold(Abs::inf(), Abs::min);
    let max = |f: fn(&Point) -> Abs| corners.iter().map(f).fold(-Abs::inf(), Abs::max);
    let (x, y) = (min(|p| p.x), min(|p| p.y));
    [
        x.to_pt(),
        y.to_pt(),
        (max(|p| p.x) - x).to_pt(),
        (max(|p| p.y) - y).to_pt(),
    ]
}

// "line column file" for the source behind a point, when it is in the document's own tree
fn inverse(
    world: &LocateWorld,
    document: &PagedDocument,
    page: usize,
    x: f64,
    y: f64,
) -> Option<String> {
    let frame = without_links(&document.pages().get(page.checked_sub(1)?)?.frame);
    let Jump::File(id, offset) =
        jump_from_click_in_frame(world, document, &frame, Point::new(Abs::pt(x), Abs::pt(y)))?
    else {
        return None;
    };
    if matches!(id.root(), VirtualRoot::Package(_)) {
        return None;
    }
    let source = world.source(id).ok()?;
    let line = source.lines().byte_to_line(offset)?;
    let start = source.lines().line_to_byte(line)?;
    let column = source.text()[start..offset].encode_utf16().count();
    Some(format!(
        "{} {} {}\n",
        line + 1,
        column + 1,
        world.path(id).ok()?.display()
    ))
}

// A link's text maps to its source rather than to where the link goes
fn without_links(frame: &Frame) -> Frame {
    let mut out = Frame::new(frame.size(), frame.kind());
    for (pos, item) in frame.items() {
        match item {
            FrameItem::Link(..) => {}
            FrameItem::Group(group) => {
                let mut group = group.clone();
                group.frame = without_links(&group.frame);
                out.push(*pos, FrameItem::Group(group));
            }
            item => out.push(*pos, item.clone()),
        }
    }
    out
}

fn utf16_column_to_byte(text: &str, start: usize, column: usize) -> usize {
    let mut units = 0;
    for (index, c) in text[start..].char_indices() {
        if units >= column || c == '\n' {
            return start + index;
        }
        units += c.len_utf16();
    }
    text.len()
}
