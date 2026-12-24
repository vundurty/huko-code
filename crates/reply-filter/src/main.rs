//! Checks a reply (on stdin) against a project folder, for testing the filter.
//!
//!   reply-filter <project-dir> [--public <folder>]... [--private-only] [--json] < reply.txt
//!
//! Files under a --public folder are what the browser gets anyway: they count
//! as code, but their numbers aren't secret. --private-only leaves them out of
//! the index, to check a file the preview serves against the private code.

use reply_filter::Index;
use std::io::Read;
use std::path::Path;

fn main() {
    let mut args = std::env::args().skip(1);
    let mut root = None;
    let mut public = Vec::new();
    let (mut private_only, mut json) = (false, false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--public" => public.push(args.next().expect("--public needs a folder")),
            "--private-only" => private_only = true,
            "--json" => json = true,
            _ => root = Some(a),
        }
    }
    let root = root.expect(
        "usage: reply-filter <project-dir> [--public <folder>]... [--private-only] [--json]",
    );
    let index = Index::from_dir(Path::new(&root), &public, private_only);

    let mut reply = String::new();
    std::io::stdin()
        .read_to_string(&mut reply)
        .expect("reply on stdin");
    let checked = index.check(&reply);

    if json {
        let findings: Vec<_> = checked
            .findings
            .iter()
            .map(|f| serde_json::json!({ "kind": f.kind.name(), "file": f.file, "text": f.text }))
            .collect();
        let out = serde_json::json!({ "clean": checked.clean(), "text": checked.text, "findings": findings });
        println!("{out}");
    } else {
        print!("{}", checked.text);
        eprintln!(
            "{} finding(s), {} file(s) indexed",
            checked.findings.len(),
            index.files()
        );
    }
}
