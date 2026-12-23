//! `.runeignore` support: gitignore-style rules that exclude paths from a
//! library scan. Any file named `.runeignore` found under the scan root is
//! parsed as rules scoped to the directory that contains it, and works the
//! same for every `FsIo` backend because the rules only ever see paths.

use regex::Regex;
use std::path::{Component, Path, PathBuf};

/// The file name that carries ignore rules in any directory.
pub const IGNORE_FILE_NAME: &str = ".runeignore";

#[derive(Debug)]
enum IgnoreMatcher {
    Literal(String),
    Prefix(String),
    Suffix(String),
    Contains(String),
    Regex(Regex),
}

/// One parsed line of a `.runeignore` file.
#[derive(Debug)]
struct IgnoreRule {
    matcher: IgnoreMatcher,
    /// The pattern contains a `/` (after stripping a leading one), so it is
    /// matched against the whole path relative to the `.runeignore` directory.
    anchored: bool,
    /// A leading `!` inverts the rule: the last matching rule wins.
    negated: bool,
    /// A trailing `/` restricts the rule to directories and their contents.
    dir_only: bool,
}

impl IgnoreRule {
    fn matches(&self, rel: &str, is_dir: bool) -> bool {
        // A directory-only rule never matches a file directly; what is
        // beneath a matched directory is caught by the ancestor check in
        // `IgnoreSet::is_ignored`.
        if self.dir_only && !is_dir {
            return false;
        }
        // Unanchored rules contain no `/` and match only the candidate's
        // own name; ancestor directories are checked separately in
        // `IgnoreSet::is_ignored`.
        let target = if self.anchored {
            rel
        } else {
            rel.rsplit('/').next().unwrap_or(rel)
        };
        match &self.matcher {
            IgnoreMatcher::Literal(lit) => target == lit,
            IgnoreMatcher::Prefix(prefix) => target.starts_with(prefix),
            IgnoreMatcher::Suffix(suffix) => target.ends_with(suffix),
            IgnoreMatcher::Contains(needle) => target.contains(needle),
            IgnoreMatcher::Regex(regex) => regex.is_match(target),
        }
    }
}

/// The rules of a single `.runeignore` file, scoped to the directory holding it.
#[derive(Debug)]
struct IgnoreFile {
    base: PathBuf,
    rules: Vec<IgnoreRule>,
}

/// Every `.runeignore` under a scan root, ordered from the shallowest scope
/// (closest to the root) to the deepest, so a deeper file can override a
/// shallower one, like gitignore.
#[derive(Debug, Default)]
pub struct IgnoreSet {
    files: Vec<IgnoreFile>,
}

impl IgnoreSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Parse the content of a `.runeignore` that lives in `base`.
    pub fn add_file(&mut self, base: PathBuf, content: &str) {
        let rules = parse_rules(content);
        if !rules.is_empty() {
            self.files.push(IgnoreFile { base, rules });
        }
    }

    /// Order the scopes from the shallowest to the deepest directory.
    pub fn sort_by_depth(&mut self) {
        self.files
            .sort_by_key(|file| file.base.components().count());
    }

    /// Whether `path` (under `root`) is excluded by any `.runeignore`.
    pub fn is_ignored(&self, root: &Path, path: &Path, is_dir: bool) -> bool {
        if self.files.is_empty() {
            return false;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            return false;
        };
        // An ignored ancestor directory ignores everything inside it, and a
        // negation cannot re-include a path inside an ignored directory.
        let components: Vec<Component> = rel.components().collect();
        let mut ancestor = root.to_path_buf();
        for component in &components[..components.len().saturating_sub(1)] {
            ancestor.push(component);
            if self.matches(&ancestor, true) {
                return true;
            }
        }
        self.matches(path, is_dir)
    }

    /// Evaluate every applicable rule against `path`; the last match wins.
    fn matches(&self, path: &Path, is_dir: bool) -> bool {
        let mut ignored = false;
        for file in &self.files {
            let Ok(rel) = path.strip_prefix(&file.base) else {
                continue;
            };
            if rel.as_os_str().is_empty() {
                continue;
            }
            let rel = path_to_slashes(rel);
            for rule in &file.rules {
                if rule.matches(&rel, is_dir) {
                    ignored = !rule.negated;
                }
            }
        }
        ignored
    }
}

/// Parse every rule line of one `.runeignore` file.
fn parse_rules(content: &str) -> Vec<IgnoreRule> {
    // A UTF-8 BOM on the first line is not part of the first pattern.
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    content.lines().filter_map(parse_rule).collect()
}

/// Parse one line into a rule, or `None` for blank lines and comments.
fn parse_rule(line: &str) -> Option<IgnoreRule> {
    let line = strip_trailing_spaces(line);
    if line.trim().is_empty() || line.starts_with('#') {
        return None;
    }
    let (negated, pattern) = if let Some(rest) = line.strip_prefix('!') {
        (true, rest)
    } else if line.starts_with("\\!") || line.starts_with("\\#") {
        // An escaped leading `!` or `#` is a literal pattern character.
        (false, &line[1..])
    } else {
        (false, line)
    };
    let (dir_only, pattern) = match pattern.strip_suffix('/') {
        Some(rest) => (true, rest),
        None => (false, pattern),
    };
    if pattern.is_empty() {
        return None;
    }
    let (anchored, pattern) = match pattern.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (pattern.contains('/'), pattern),
    };
    // An unanchored pattern holds no `/`, so its body is a single segment
    // matched against one path segment at any depth.
    let matcher = if !pattern.contains(['*', '?', '[', '\\']) {
        IgnoreMatcher::Literal(pattern.to_owned())
    } else if !anchored
        && !pattern.contains(['?', '[', '\\'])
        && let Some(rest) = pattern.strip_prefix('*').and_then(|s| s.strip_suffix('*'))
        && !rest.is_empty()
        && !rest.contains('*')
    {
        IgnoreMatcher::Contains(rest.to_owned())
    } else if !anchored
        && !pattern.contains(['?', '[', '\\'])
        && let Some(rest) = pattern.strip_prefix('*')
        && !rest.is_empty()
        && !rest.contains('*')
    {
        IgnoreMatcher::Suffix(rest.to_owned())
    } else if !anchored
        && !pattern.contains(['?', '[', '\\'])
        && let Some(rest) = pattern.strip_suffix('*')
        && !rest.is_empty()
        && !rest.contains('*')
    {
        IgnoreMatcher::Prefix(rest.to_owned())
    } else {
        let regex = match Regex::new(&format!("(?s)^{}$", glob_body(pattern))) {
            Ok(regex) => regex,
            Err(error) => {
                log::warn!("Skipping invalid .runeignore pattern {pattern:?}: {error}");
                return None;
            }
        };
        IgnoreMatcher::Regex(regex)
    };
    Some(IgnoreRule {
        matcher,
        anchored,
        negated,
        dir_only,
    })
}

/// Remove trailing spaces, keeping ones escaped with a backslash.
fn strip_trailing_spaces(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == b' ' {
        let mut backslashes = 0;
        let mut index = end - 1;
        while index > 0 && bytes[index - 1] == b'\\' {
            backslashes += 1;
            index -= 1;
        }
        if backslashes % 2 == 1 {
            break;
        }
        end -= 1;
    }
    &line[..end]
}

/// Render a relative path with `/` separators so patterns match on any OS.
fn path_to_slashes(path: &Path) -> String {
    let mut result = String::new();
    for component in path.components() {
        if !result.is_empty() {
            result.push('/');
        }
        result.push_str(&component.as_os_str().to_string_lossy());
    }
    result
}

/// Compile a glob that may span path segments into a regex body without
/// anchors. `**` as a whole segment matches zero or more path segments.
fn glob_body(pattern: &str) -> String {
    if pattern == "**" {
        return ".*".to_string();
    }
    let segments: Vec<&str> = pattern.split('/').collect();
    let last = segments.len() - 1;
    let mut body = String::new();
    for (index, segment) in segments.iter().enumerate() {
        if *segment == "**" {
            if index == 0 {
                // `**/x` also matches `x` itself.
                body.push_str("(?:[^/]+/)*");
            } else if index == last {
                // `x/**` matches everything inside `x`, not `x` itself, so
                // `!x/keep.flac` can still re-include files inside `x`.
                body.push_str("/.+");
            } else if segments[index - 1] == "**" {
                body.push_str("(?:[^/]+/)*");
            } else {
                // `a/**/b` also matches `a/b`.
                body.push_str("/(?:[^/]+/)*");
            }
        } else {
            if index > 0 && segments[index - 1] != "**" {
                body.push('/');
            }
            segment_body(segment, &mut body);
        }
    }
    body
}

/// Compile one glob segment (no `/`) into a regex body: `*` and `**` match
/// non-`/` characters, `?` one non-`/` character, `[...]` a character class,
/// and a backslash quotes the next character.
fn segment_body(segment: &str, body: &mut String) {
    let chars: Vec<char> = segment.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '*' => {
                body.push_str("[^/]*");
                index += if index + 1 < chars.len() && chars[index + 1] == '*' {
                    2
                } else {
                    1
                };
            }
            '?' => {
                body.push_str("[^/]");
                index += 1;
            }
            '[' => match parse_char_class(&chars, index) {
                Some((class, next)) => {
                    body.push_str(&class);
                    index = next;
                }
                None => {
                    body.push_str("\\[");
                    index += 1;
                }
            },
            '\\' if index + 1 < chars.len() => {
                body.push_str(&regex::escape(&chars[index + 1].to_string()));
                index += 2;
            }
            c => {
                body.push_str(&regex::escape(&c.to_string()));
                index += 1;
            }
        }
    }
}

/// Parse a `[...]` glob character class starting at `chars[start] == '['`.
/// Returns the regex class and the index just past the closing `]`, or `None`
/// when the class is unterminated, in which case `[` is a literal.
fn parse_char_class(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut index = start + 1;
    let mut negated = false;
    if index < chars.len() && (chars[index] == '!' || chars[index] == '^') {
        negated = true;
        index += 1;
    }
    let mut body = String::new();
    // A `]` right after `[` or the negation is a literal member.
    if index < chars.len() && chars[index] == ']' {
        body.push_str("\\]");
        index += 1;
    }
    while index < chars.len() && chars[index] != ']' {
        if chars[index] == '\\' && index + 1 < chars.len() {
            body.push_str(&regex::escape(&chars[index + 1].to_string()));
            index += 2;
        } else {
            let c = chars[index];
            if matches!(c, '\\' | ']' | '^') {
                body.push('\\');
            }
            body.push(c);
            index += 1;
        }
    }
    if index >= chars.len() {
        return None;
    }
    let mut class = String::from("[");
    if negated {
        class.push('^');
    }
    class.push_str(&body);
    class.push(']');
    Some((class, index + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        PathBuf::from("/music")
    }

    /// A set whose only `.runeignore` lives in `base_rel` under `/music`.
    fn single_set(base_rel: &str, content: &str) -> IgnoreSet {
        let mut set = IgnoreSet::new();
        set.add_file(root().join(base_rel), content);
        set.sort_by_depth();
        set
    }

    fn ignored(set: &IgnoreSet, rel: &str, is_dir: bool) -> bool {
        set.is_ignored(&root(), &root().join(rel), is_dir)
    }

    #[test]
    fn blank_and_comment_lines_produce_no_rules() {
        let set = single_set(".", "\n   \n\t\n# comment\n");
        assert!(set.is_empty());
        assert!(!ignored(&set, "anything.flac", false));
    }

    #[test]
    fn bom_on_the_first_line_is_stripped() {
        let set = single_set(".", "\u{feff}*.tmp\n");
        assert!(ignored(&set, "a.tmp", false));
        assert!(ignored(&set, "sub/a.tmp", false));
        assert!(!ignored(&set, "a.flac", false));
    }

    #[test]
    fn unanchored_negation_does_not_match_parent_directory_name() {
        let set = single_set(".", "*.flac\n!sub\n");
        assert!(ignored(&set, "sub/track.flac", false));
        assert!(!ignored(&set, "sub", true));
    }

    #[test]
    fn relative_empty_root_works_for_remote_and_saf_paths() {
        let mut set = IgnoreSet::new();
        set.add_file(PathBuf::from(""), "drafts/\n*.wav\n");
        set.sort_by_depth();
        assert!(set.is_ignored(Path::new(""), Path::new("drafts/a.flac"), false));
        assert!(set.is_ignored(Path::new(""), Path::new("Album/a.wav"), false));
        assert!(!set.is_ignored(Path::new(""), Path::new("Album/a.flac"), false));
    }

    #[test]
    fn escaped_hash_is_a_literal_pattern() {
        let set = single_set(".", "\\#file\n");
        assert!(ignored(&set, "#file", false));
        assert!(!ignored(&set, "xfile", false));
    }

    #[test]
    fn trailing_spaces_are_stripped_unless_escaped() {
        let set = single_set(".", "foo   \nbar\\ \n");
        assert!(ignored(&set, "foo", false));
        assert!(ignored(&set, "bar ", false));
        assert!(!ignored(&set, "bar", false));
    }

    #[test]
    fn prefix_suffix_and_contains_fast_paths_match_glob_semantics() {
        let set = single_set(".", "demo*\n*.tmp\n*live*\n/root*\n");
        assert!(matches!(
            set.files[0].rules[0].matcher,
            IgnoreMatcher::Prefix(_)
        ));
        assert!(matches!(
            set.files[0].rules[1].matcher,
            IgnoreMatcher::Suffix(_)
        ));
        assert!(matches!(
            set.files[0].rules[2].matcher,
            IgnoreMatcher::Contains(_)
        ));
        assert!(matches!(
            set.files[0].rules[3].matcher,
            IgnoreMatcher::Regex(_)
        ));

        assert!(ignored(&set, "demo_01.flac", false));
        assert!(ignored(&set, "sub/demo_01.flac", false));
        assert!(!ignored(&set, "my_demo.flac", false));

        assert!(ignored(&set, "a.tmp", false));
        assert!(ignored(&set, "sub/b.tmp", false));
        assert!(!ignored(&set, "a.tmp.bak", false));

        assert!(ignored(&set, "concert_live_2025.flac", false));
        assert!(ignored(&set, "sub/live.flac", false));
        assert!(!ignored(&set, "album.flac", false));

        // Anchored `/root*` matches at root only (not inside `other/`).
        assert!(ignored(&set, "rootfile.flac", false));
        assert!(!ignored(&set, "other/rootfile.flac", false));
        // Ancestor directory `root` matches `/root*`, so children are ignored.
        assert!(ignored(&set, "root/file.flac", false));
    }

    #[test]
    fn negation_re_includes_a_file_matched_earlier() {
        let set = single_set(".", "*.log\n!keep.log\n");
        assert!(ignored(&set, "a.log", false));
        assert!(ignored(&set, "sub/a.log", false));
        assert!(!ignored(&set, "keep.log", false));
        assert!(!ignored(&set, "sub/keep.log", false));
    }

    #[test]
    fn last_matching_rule_wins_in_both_directions() {
        let set = single_set(".", "!keep.log\n*.log\n");
        assert!(ignored(&set, "keep.log", false));
    }

    #[test]
    fn escaped_bang_is_a_literal_pattern() {
        let set = single_set(".", "\\!important\n");
        assert!(ignored(&set, "!important", false));
        assert!(!ignored(&set, "important", false));
    }

    #[test]
    fn directory_rule_ignores_the_directory_and_everything_beneath() {
        let set = single_set(".", "build/\n");
        assert!(ignored(&set, "build", true));
        assert!(!ignored(&set, "build", false));
        assert!(ignored(&set, "build/out.bin", false));
        assert!(ignored(&set, "sub/build/deep.bin", false));
        assert!(!ignored(&set, "builds", true));
    }

    #[test]
    fn anchored_leading_slash_only_matches_at_the_runeignore_directory() {
        let set = single_set(".", "/top.flac\n");
        assert!(ignored(&set, "top.flac", false));
        assert!(!ignored(&set, "sub/top.flac", false));
    }

    #[test]
    fn internal_slash_anchors_the_pattern() {
        let set = single_set(".", "docs/readme.md\n");
        assert!(ignored(&set, "docs/readme.md", false));
        assert!(!ignored(&set, "other/readme.md", false));
        assert!(!ignored(&set, "docs/sub/readme.md", false));
    }

    #[test]
    fn unanchored_pattern_matches_a_segment_at_any_depth() {
        let set = single_set(".", "*.tmp\n");
        assert!(ignored(&set, "a.tmp", false));
        assert!(ignored(&set, "sub/deep/a.tmp", false));
        assert!(!ignored(&set, "sub", false));
        assert!(!ignored(&set, "a.flac", false));
    }

    #[test]
    fn star_and_question_do_not_cross_slashes() {
        let set = single_set(".", "track??.flac\n");
        assert!(ignored(&set, "track01.flac", false));
        assert!(ignored(&set, "sub/track01.flac", false));
        assert!(!ignored(&set, "track1.flac", false));
        // `*` matches within one segment only.
        let set = single_set(".", "a/*\n");
        assert!(ignored(&set, "a/b", false));
        assert!(ignored(&set, "a/b/c.txt", false));
        assert!(!ignored(&set, "x/a/b", false));
    }

    #[test]
    fn double_star_matches_zero_or_more_segments() {
        let set = single_set(".", "**/temp\n");
        assert!(ignored(&set, "temp", false));
        assert!(ignored(&set, "a/temp", false));
        assert!(ignored(&set, "a/b/temp", false));

        let set = single_set(".", "x/**\n!x/keep.flac\n");
        assert!(!ignored(&set, "x", true));
        assert!(ignored(&set, "x/a", false));
        assert!(ignored(&set, "x/a/b", false));
        assert!(!ignored(&set, "x/keep.flac", false));
        assert!(!ignored(&set, "y/a", false));

        let set = single_set(".", "a/**/b\n");
        assert!(ignored(&set, "a/b", false));
        assert!(ignored(&set, "a/x/b", false));
        assert!(ignored(&set, "a/x/y/b", false));
        assert!(!ignored(&set, "a/x/c", false));
        assert!(!ignored(&set, "z/a/b", false));
    }

    #[test]
    fn character_classes_match_single_characters() {
        let set = single_set(".", "[abc].flac\n");
        assert!(ignored(&set, "a.flac", false));
        assert!(!ignored(&set, "d.flac", false));

        let set = single_set(".", "track[0-9].flac\n");
        assert!(ignored(&set, "track5.flac", false));
        assert!(!ignored(&set, "trackx.flac", false));

        let set = single_set(".", "[!0-9].flac\n");
        assert!(ignored(&set, "x.flac", false));
        assert!(!ignored(&set, "5.flac", false));
    }

    #[test]
    fn escaped_wildcard_is_a_literal_character() {
        let set = single_set(".", "\\*.flac\n");
        assert!(ignored(&set, "*.flac", false));
        assert!(!ignored(&set, "a.flac", false));
    }

    #[test]
    fn deeper_runeignore_overrides_shallower_one() {
        let mut set = IgnoreSet::new();
        set.add_file(root().join("."), "*.flac\n");
        set.add_file(root().join("sub"), "!keep.flac\n");
        set.sort_by_depth();
        assert!(ignored(&set, "top.flac", false));
        assert!(ignored(&set, "sub/drop.flac", false));
        assert!(!ignored(&set, "sub/keep.flac", false));
    }

    #[test]
    fn deeper_runeignore_cannot_re_include_inside_an_ignored_directory() {
        let mut set = IgnoreSet::new();
        set.add_file(root().join("."), "build/\n!keep.txt\n");
        set.add_file(root().join("build"), "!keep.txt\n");
        set.sort_by_depth();
        assert!(ignored(&set, "build/keep.txt", false));
        assert!(ignored(&set, "build/other.txt", false));
    }

    #[test]
    fn rules_apply_only_beneath_their_own_directory() {
        let mut set = IgnoreSet::new();
        set.add_file(root().join("sub"), "*.flac\n");
        set.sort_by_depth();
        assert!(ignored(&set, "sub/a.flac", false));
        assert!(!ignored(&set, "a.flac", false));
        assert!(!ignored(&set, "other/sub/a.flac", false));
    }

    #[test]
    fn path_outside_the_root_is_never_ignored() {
        let set = single_set(".", "**\n");
        assert!(!set.is_ignored(&root(), &PathBuf::from("/elsewhere/a.flac"), false));
        assert!(!set.is_ignored(&root(), &root(), true));
    }

    #[test]
    fn empty_runeignore_disables_filtering() {
        let set = single_set(".", "# nothing here\n");
        assert!(set.is_empty());
        assert!(!ignored(&set, "a.flac", false));
    }

    #[test]
    fn glob_body_compiles_expected_regexes() {
        assert_eq!(glob_body("*.log"), "[^/]*\\.log");
        assert_eq!(glob_body("**/x"), "(?:[^/]+/)*x");
        assert_eq!(glob_body("x/**"), "x/.+");
        assert_eq!(glob_body("a/**/b"), "a/(?:[^/]+/)*b");
        assert_eq!(glob_body("**"), ".*");
        assert_eq!(glob_body("a/b"), "a/b");
    }

    #[test]
    fn literal_fast_path_matches_glob_semantics() {
        let set = single_set(
            ".",
            "exact.flac\ndir_only/\nsub/anchored.wav\n*.tmp\n!keep.tmp\n",
        );
        assert!(matches!(
            set.files[0].rules[0].matcher,
            IgnoreMatcher::Literal(_)
        ));
        assert!(matches!(
            set.files[0].rules[1].matcher,
            IgnoreMatcher::Literal(_)
        ));
        assert!(matches!(
            set.files[0].rules[2].matcher,
            IgnoreMatcher::Literal(_)
        ));
        assert!(matches!(
            set.files[0].rules[3].matcher,
            IgnoreMatcher::Suffix(_)
        ));

        assert!(ignored(&set, "exact.flac", false));
        assert!(ignored(&set, "nested/exact.flac", false));
        assert!(!ignored(&set, "exact.flac.bak", false));
        assert!(ignored(&set, "dir_only", true));
        assert!(!ignored(&set, "dir_only", false));
        assert!(ignored(&set, "sub/anchored.wav", false));
        assert!(!ignored(&set, "other/sub/anchored.wav", false));
        assert!(ignored(&set, "a.tmp", false));
        assert!(!ignored(&set, "keep.tmp", false));
    }
}
