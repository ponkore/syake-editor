use std::path::PathBuf;
use steel_embed::host::{EngineKind, ExtensionHost, Job};
fn main() {
    let init = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scheme/init.scm");
    let mut h = ExtensionHost::start(EngineKind::Base);
    println!("load: {:?}", h.run(Job::Load(init)).outcome);
    println!("duplicate-line: {:?}", h.run(Job::Command("duplicate-line".into())).outcome);
    println!("with-handler: {:?}", h.run_eval("(with-handler (lambda (e) 'caught) (car 1))"));
    println!("hash: {:?}", h.run_eval("(hash-ref (hash 'a 1) 'a)"));
    println!("string ops: {:?}", h.run_eval("(string-upcase \"abc\")"));
}
