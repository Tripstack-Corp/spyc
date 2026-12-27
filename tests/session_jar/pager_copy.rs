//! What spyc hands the clipboard from a file's pager, by the keys and by the
//! mouse, is the file's own text with its tabs. The clipboard here is a
//! script that keeps what it is given in a file.

use super::*;

#[path = "../common/screen.rs"]
mod screen;

const LINE: &str = "\tgo build\t./...";

#[test]
fn a_makefiles_recipe_is_copied_with_its_tabs() {
    let dirs = Dirs::new();
    let kept = dirs.root.path().join("clip");
    let script = dirs.root.path().join("clip.sh");
    let at = kept.display();
    std::fs::write(&script, format!("cat > {at}.part\nmv {at}.part {at}\n")).unwrap();
    std::fs::write(
        dirs.home.join(".spycrc.toml"),
        format!(
            "[yank]\ninclude_pager_title = false\n[clipboard]\ncommand = \"/bin/sh {}\"\n",
            script.display()
        ),
    )
    .unwrap();
    std::fs::write(
        dirs.project.join("Makefile"),
        format!("all:\n{LINE}\nend:\n"),
    )
    .unwrap();
    let mut spyc = Attached::start(&dirs, &[]);
    eventually("on the file", || dirs.context_shows("Makefile"));
    spyc.type_keys(b"\r");

    // Where the recipe is drawn, as a mouse report counts: from one.
    let drawn = "        go build        ./...";
    let find = || {
        let screen = screen::shown(&spyc.text(), (30, 100));
        let rows = screen.lines().enumerate();
        rows.into_iter().find_map(|(row, line)| {
            let at = line.find(drawn)?;
            Some((line[..at].chars().count() + 1, row + 1))
        })
    };
    eventually("the recipe is drawn at the stops", || find().is_some());
    let (col, row) = find().unwrap();

    let copied = |what: &str| {
        eventually(what, || kept.exists());
        let text = std::fs::read_to_string(&kept).unwrap();
        std::fs::remove_file(&kept).unwrap();
        text
    };
    spyc.type_keys(b"VjVy");
    assert_eq!(copied("the line is copied"), LINE);

    // Pressed inside the first tab's cells and let go inside the second's.
    let (from, to) = (col + 3, col + 18);
    spyc.type_keys(
        format!("\x1b[<0;{from};{row}M\x1b[<32;{to};{row}M\x1b[<0;{to};{row}m").as_bytes(),
    );
    assert_eq!(copied("the drag is copied"), "\tgo build\t");
    // The drag stays selected: `y` copies it again and ends it, `q` closes.
    spyc.type_keys(b"y");
    assert_eq!(copied("the selection is copied"), "\tgo build\t");
    spyc.type_keys(b"q");
    spyc.quit_spyc();
}
