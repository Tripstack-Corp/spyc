"""`scripts/licence_notices.py` lists what is built into the programs and
nothing else, each part with its texts, and fails by name where one is missing.

On stand-in crates and stand-in `cargo metadata`: nothing here runs cargo. CI's
`make licences` is the run on spyc's own crates.
"""

import contextlib
import gzip
import hashlib
import importlib.util
import io
from pathlib import Path
import re
import struct
import tempfile
import unittest
from unittest import mock
import zlib

ROOT = Path(__file__).resolve().parent.parent
MIT = ("MIT License\n\nCopyright (c) {}\n\nPermission is hereby granted, free of charge, to any person obtaining a copy\n"
       "of this.\n\nTHE SOFTWARE IS PROVIDED \"AS IS\".\n")
APACHE = "Apache License\nVersion 2.0\nTERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION\n"
GPL = "GNU GENERAL PUBLIC LICENSE\nVersion 2\nTERMS AND CONDITIONS\n"
BSD = "Redistributions in binary form must reproduce the above. Not to endorse or promote.\n"
ALLOW = ["MIT", "Apache-2.0", "BSD-3-Clause", "ISC"]
LINUX, MAC = "x86_64-unknown-linux-musl", "aarch64-apple-darwin"


def script(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / f"scripts/{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


notices = script("licence_notices")


class Case(unittest.TestCase):
    def setUp(self):
        held = tempfile.TemporaryDirectory()
        self.addCleanup(held.cleanup)
        self.d = Path(held.name)
        self.packages, self.nodes = {}, {}
        self.crate("spyc", {}, "BSD-3-Clause")
        for table in ("NATIVE", "NO_TEXT"):
            patch = mock.patch.object(notices, table, {})
            patch.start()
            self.addCleanup(patch.stop)

    def crate(self, name, files, licence="MIT", kind="lib", **more):
        at = self.d / "registry" / f"{name}-1.0.0"
        for path, text in files.items():
            (at / path).parent.mkdir(parents=True, exist_ok=True)
            (at / path).write_text(text, encoding="utf-8")
        self.packages[name] = {"id": name, "name": name, "version": "1.0.0", "license": licence, "license_file": None,
                               "manifest_path": str(at / "Cargo.toml"), "source": "registry", "repository": None,
                               "targets": [{"kind": [kind]}], "dependencies": [], "features": {}, "authors": [], **more}
        self.nodes[name] = {"id": name, "deps": [], "features": []}
        return at

    def needs(self, of, name, *kinds, optional=False):
        self.packages[of]["dependencies"] += [{"name": name, "rename": None, "kind": kind, "optional": optional}
                                              for kind in kinds or [None]]
        self.nodes[of]["deps"].append({"pkg": name, "dep_kinds": [{"kind": kind, "target": None} for kind in kinds or [None]]})

    def metadata(self):
        return {"packages": list(self.packages.values()), "resolve": {"nodes": list(self.nodes.values())},
                "workspace_members": ["spyc"]}

    def parts(self, *triples):
        return notices.crate_parts({triple: self.metadata() for triple in triples or [LINUX]}, ALLOW)[0]

    def names(self):
        return sorted(part.name for part in self.parts())

    def refused(self, *words):
        with self.assertRaises(SystemExit) as raised:
            self.parts()
        for word in words:
            self.assertIn(word, str(raised.exception))
        return str(raised.exception)


class WhatIsBuiltIn(Case):
    def test_a_normal_dependency_of_a_dependency_is_listed(self):
        self.crate("one", {"LICENSE": MIT.format("One")})
        self.crate("two", {"LICENSE": MIT.format("Two")})
        self.needs("spyc", "one")
        self.needs("one", "two")
        self.assertEqual(self.names(), ["one", "two"])

    def test_a_dev_or_build_dependency_and_what_only_it_needs_is_not(self):
        for kind in ("dev", "build"):
            self.crate(f"for-{kind}", {})
            self.crate(f"under-{kind}", {})
            self.needs("spyc", f"for-{kind}", kind)
            self.needs(f"for-{kind}", f"under-{kind}")
        self.crate("one", {"LICENSE": MIT.format("One")})
        self.needs("spyc", "one", "dev", None)
        self.assertEqual(self.names(), ["one"])

    def test_an_optional_dependency_no_feature_turns_on_is_not(self):
        """cargo's graph has it for `one?/fast` alone, which turns it on only
        if something else does."""
        self.crate("one", {"LICENSE": MIT.format("One")})
        self.needs("spyc", "one", optional=True)
        self.packages["spyc"]["features"] = {"fast": ["one?/fast"], "all": ["dep:one"], "old": ["one/fast"]}
        for on, names in (([], []), (["fast"], []), (["fast", "all"], ["one"]), (["old"], ["one"]), (["one"], ["one"])):
            with self.subTest(on):
                self.nodes["spyc"]["features"] = on
                self.assertEqual(self.names(), names)

    def test_a_proc_macro_and_what_only_it_needs_is_not(self):
        self.crate("derive", {}, kind="proc-macro")
        self.crate("syn", {})
        self.needs("spyc", "derive")
        self.needs("derive", "syn")
        self.assertEqual(self.names(), [])

    def test_a_build_dependency_whose_c_code_is_compiled_in_is_listed(self):
        self.crate("sys", {"LICENSE": MIT.format("Sys")})
        self.crate("c-src", {"LICENSE": MIT.format("C"), "c/one.c": "int one;"})
        self.needs("spyc", "sys")
        self.needs("sys", "c-src", "build")
        self.refused("c-src 1.0.0", "NATIVE")
        notices.NATIVE["c-src"] = "its own"
        self.assertEqual(self.names(), ["c-src", "sys"])

    def test_c_code_nobody_named_fails_and_a_tests_own_doesnt(self):
        at = self.crate("one", {"LICENSE": MIT.format("One"), "tests/a.c": "int a;"})
        self.needs("spyc", "one")
        self.assertEqual(self.names(), ["one"])
        (at / "vendor").mkdir()
        (at / "vendor/b.S").write_text("nop")
        self.refused("one 1.0.0", "NATIVE")

    def test_a_part_of_some_targets_says_which(self):
        self.crate("one", {"LICENSE": MIT.format("One")})
        mac = self.metadata()
        mac["resolve"] = {"nodes": [dict(node, deps=[]) for node in self.nodes.values()]}
        self.needs("spyc", "one")
        parts, _ = notices.crate_parts({LINUX: self.metadata(), MAC: mac}, ALLOW)
        self.assertEqual([part.only for part in parts], [LINUX])
        self.assertEqual([part.only for part in self.parts(LINUX, MAC)], [""])


class Texts(Case):
    def one(self, files, licence="MIT", **more):
        self.crate("one", files, licence, **more)
        self.needs("spyc", "one")

    def test_a_missing_text_fails_with_every_such_crates_name(self):
        self.one({"README.md": "MIT licensed"})
        self.crate("two", {"LICENSE-APACHE": APACHE})
        self.needs("spyc", "two")
        self.refused("one 1.0.0", "two 1.0.0")

    def test_a_text_the_repository_keeps_stands_in_for_a_named_crate_alone(self):
        self.one({})
        with mock.patch.object(notices, "KEPT", self.d):
            (self.d / "one.txt").write_text(MIT.format("Kept"))
            notices.NO_TEXT["one"] = ("MIT", "one.txt", "it ships none")
            (self.d / "registry/one-1.0.0").mkdir(parents=True)
            (self.d / "registry/one-1.0.0/COPYING").write_text("Copyright One. MIT, see elsewhere.")
            kept, own = self.parts()[0].texts
            self.assertIn("Kept", kept[1])
            self.assertEqual(own[0], "COPYING")
            (self.d / "registry/one-1.0.0/LICENSE").write_text(MIT.format("Its own"))
            self.refused("one 1.0.0", "NO_TEXT")

    def test_the_licence_taken_is_allowed_and_has_its_text(self):
        both = {"LICENSE-MIT": MIT.format("One"), "LICENSE-APACHE": APACHE}
        gpl = {"LICENSE-APACHE": APACHE, "COPYING": GPL}
        for licence, files, taken in (
                ("Apache-2.0 OR MIT", both, "LICENSE-MIT"),
                ("MIT/Apache-2.0", both, "LICENSE-MIT"),
                ("GPL-2.0 OR Apache-2.0", gpl, "LICENSE-APACHE"),
                ("MIT OR Apache-2.0", {"LICENSE-APACHE": APACHE}, "LICENSE-APACHE"),
                ("(GPL-2.0 OR MIT) AND Apache-2.0", {**both, **gpl}, "LICENSE-APACHE LICENSE-MIT")):
            with self.subTest(licence):
                at = self.crate(f"c{len(self.packages)}", files, licence)
                found = notices.crate_texts(notices.held_texts(at), licence, ALLOW)
                self.assertEqual(" ".join(name for name, _ in found[1]), taken)
        for licence in ("GPL-2.0", "MIT AND GPL-2.0", "Apache-2.0 WITH LLVM-exception"):
            with self.subTest(licence):
                self.assertIsNone(notices.crate_texts(notices.held_texts(at), licence, ALLOW))

    def test_a_notice_and_the_licence_of_code_from_others_go_along(self):
        self.one({"LICENSE": MIT.format("One"), "NOTICE": "One uses two.", "zstd/LICENSE": BSD, "zstd/COPYING": GPL,
                  "src/license.rs": "// MIT"})
        self.assertEqual([name for name, _ in self.parts()[0].texts], ["LICENSE", "NOTICE", "zstd/LICENSE"])

    def test_a_holder_only_a_comment_names_is_quoted_once(self):
        ours = "// Copyright 2020 The One Authors.\n// See LICENSE.\nfn a() {}\n"
        self.one({"LICENSE": MIT.format("2020 One Authors"),
                  "src/lib.rs": ours + 'let s = "Copyright 2001 A String";\n',
                  "src/a.rs": "/*\n * Copyright (c) 1994 Anthony Dekker\n *\n * Keep this notice.\n */\nfn b() {}\n",
                  "src/b.rs": "    // Copyright (C) 1995 Anthony Dekker. All rights reserved.\n",
                  "src/c.rs": "/// (c) 2015, Independent JPEG Group\n/// Say so.\nfn c() {}\n",
                  "tests/t.rs": "// Copyright 2009 Tests\n"})
        part, = self.parts()
        self.assertEqual(part.texts[1:], [("src/a.rs", "Copyright (c) 1994 Anthony Dekker\n\nKeep this notice.\n"),
                                          ("src/c.rs", "(c) 2015, Independent JPEG Group\nSay so.\n")])
        said = "This software is based in part on the work of the Independent JPEG Group."
        self.assertIn(said, notices.render([part], [LINUX]))
        self.assertNotIn(said, notices.render([part._replace(texts=part.texts[:2])], [LINUX]))

    def test_a_holder_named_without_a_year_is_quoted(self):
        self.one({"LICENSE": MIT.format("2020 One"),
                  "src/a.rs": "// Dual licensed, but\n// copyright Anna Dekker.\nfn a() {}\n",
                  "src/b.rs": "// Copyright Bo Lund <b@x>\n", "src/c.rs": "// The Copyright License, by copyright law.\n"})
        self.assertEqual([name for name, _ in self.parts()[0].texts], ["LICENSE", "src/a.rs", "src/b.rs"])

    def test_a_holder_only_the_licence_not_taken_names_is_kept(self):
        end = "\n   Copyright {}\n\n   Licensed under the Apache License\n"
        for named, kept in (("2019 The Two Developers", ["Copyright 2019 The Two Developers"]),
                            ("[2015] [Dan B]", ["Copyright [2015] [Dan B]"]),
                            ("[yyyy] [name of copyright owner]", []), ("2020 One Authors", [])):
            with self.subTest(named):
                self.setUp()
                self.one({"LICENSE-MIT": MIT.format("2020 One Authors"), "LICENSE-APACHE": APACHE + end.format(named)},
                         "MIT OR Apache-2.0")
                part, = self.parts()
                self.assertEqual([text.strip() for _, text in part.texts[1:]], kept)
                self.assertTrue(all("LICENSE-APACHE" in name for name, _ in part.texts[1:]))

    def test_a_holder_only_the_readme_names_is_kept(self):
        """two-face says there whose the syntaxes it embeds are."""
        self.one({"LICENSE": MIT.format("2020 One"), "README.md": "# One\n\nCopyright (c) 2018 bat-developers.\n"})
        self.assertEqual(self.parts()[0].texts[1:],
                         [("README.md, its copyright lines", "Copyright (c) 2018 bat-developers.\n")])

    def test_a_second_holder_on_a_line_is_one_too(self):
        """memoffset names `Gilad Naaman, Ralf Jung` in one file alone."""
        self.one({"LICENSE": MIT.format("2017 Gil Naaman"),
                  "src/a.rs": "// Copyright (c) 2020 Gil Naaman, Ralf Jung\n//\n// Keep this.\nfn a() {}\n",
                  "src/b.rs": "// Copyright 2017 Gil Naaman, All Rights Reserved.\nfn b() {}\n"})
        self.assertEqual(self.parts()[0].texts[1:],
                         [("src/a.rs", "Copyright (c) 2020 Gil Naaman, Ralf Jung\n\nKeep this.\n")])

    def test_the_file_a_licence_names_its_holders_in_goes_along(self):
        """unicode-bidi's holders are `given in the file AUTHORS`."""
        self.one({"LICENSE": MIT.format("2015 The One Developers (see AUTHORS)"), "AUTHORS": "Ann B\n",
                  "src/authors.rs": "fn a() {}\n"})
        self.assertEqual([name for name, _ in self.parts()[0].texts], ["AUTHORS", "LICENSE"])

    def test_a_text_in_latin_1_is_read_whole(self):
        at = self.crate("one", {})
        (at / "LICENSE").parent.mkdir(parents=True)
        (at / "LICENSE").write_bytes(MIT.format("2009 Jörg Müller").encode("latin-1"))
        self.needs("spyc", "one")
        self.assertEqual(self.parts()[0].texts, [("LICENSE", MIT.format("2009 Jörg Müller"))])

    def test_two_versions_of_a_crate_each_have_their_own_text(self):
        self.one({"LICENSE": MIT.format("2001 Old")})
        at = self.crate("newer", {"LICENSE": MIT.format("2002 New")})
        self.packages["newer"].update(name="one", version="2.0.0", manifest_path=str(at / "Cargo.toml"))
        self.needs("spyc", "one")
        self.nodes["spyc"]["deps"][-1]["pkg"] = "newer"
        said = {part.version: part.texts[0][1] for part in self.parts()}
        self.assertEqual(said, {"1.0.0": MIT.format("2001 Old"), "2.0.0": MIT.format("2002 New")})

    def test_a_crate_whose_texts_name_no_holder_says_its_authors(self):
        self.one({"LICENSE": APACHE}, "Apache-2.0", authors=["Kat Long <k@x>", "Bo"])
        self.assertIn("Kat Long <k@x>\nBo", self.parts()[0].texts[-1][1])
        self.setUp()
        self.one({"LICENSE": MIT.format("2020 One")}, authors=["Kat Long"])
        self.assertEqual(len(self.parts()[0].texts), 1)

    def test_a_file_the_manifest_names_counts(self):
        self.one({"legal.txt": MIT.format("One")}, license_file="legal.txt")
        self.assertEqual([name for name, _ in self.parts()[0].texts], ["legal.txt"])

    def test_a_crate_without_a_licence_or_with_one_that_cant_be_read_fails(self):
        self.one({"LICENSE": MIT.format("One")}, None)
        self.refused("one 1.0.0", "names no licence")
        self.packages["one"]["license"] = "MIT Apache-2.0"
        self.refused("one 1.0.0", "MIT Apache-2.0")


class TheFile(Case):
    def test_a_text_two_crates_share_is_there_once_with_both(self):
        for name, text in (("one", MIT.format("Both")), ("two", MIT.format("Both").replace("\n", "\r\n")),
                           ("three", MIT.format("Three"))):
            self.crate(name, {"LICENSE": text})
            self.needs("spyc", name)
        text = notices.render(self.parts(), [LINUX])
        self.assertEqual(text.count("Copyright (c) Both"), 1)
        self.assertEqual(text.count("Copyright (c) Three"), 1)
        self.assertIn("of:\n  one 1.0.0: LICENSE\n  two 1.0.0: LICENSE\n=", text)
        self.assertNotIn("\r", text)

    def test_its_head_is_what_the_packing_of_a_release_checks(self):
        self.crate("one", {"LICENSE": MIT.format("One")})
        self.needs("spyc", "one")
        text = notices.render(self.parts(), notices.targets())
        archives = script("release_archives")
        archives.checked_notices(text.encode(), "here")
        lock = hashlib.sha256((ROOT / "Cargo.lock").read_bytes()).hexdigest()
        self.assertIn(f"Cargo.lock {lock}", text.partition("\nPARTS\n")[0])
        for spoilt in (text.replace(lock, "0" * 64), text[:-40]):
            with self.assertRaises(SystemExit):
                archives.checked_notices(spoilt.encode(), "here")

    def test_it_is_the_same_whatever_order_cargo_and_the_disk_give(self):
        for name in ("one", "Two", "three"):
            self.crate(name, {"LICENSE": MIT.format(name), "NOTICE": name})
            self.needs("spyc", name)
        first = notices.render(self.parts(LINUX, MAC), [LINUX, MAC])
        self.packages = dict(reversed(self.packages.items()))
        self.nodes["spyc"]["deps"].reverse()
        self.assertEqual(notices.render(self.parts(MAC, LINUX), [MAC, LINUX]), first)
        self.assertNotIn(str(self.d), first)
        self.assertRegex(first, r"(?s)PARTS.*\none 1.0.0\n.*\nthree 1.0.0\n.*\nTwo 1.0.0\n.*TEXTS")


class WhatNoCrateSays(unittest.TestCase):
    CRATE = ROOT / "crates/spyc-vt-sys"

    def archived(self):
        return notices.archived_parts(self.CRATE, notices.targets())

    def test_every_member_of_the_vendored_archives_is_somebodys(self):
        with mock.patch.object(notices, "ARCHIVED", {k: v for k, v in notices.ARCHIVED.items() if k != "simdutf.o"}), \
                self.assertRaises(SystemExit) as raised:
            self.archived()
        self.assertIn("simdutf.o", str(raised.exception))

    def test_the_vendored_archives_libraries_each_have_their_holders_notice(self):
        """What Ghostty's build.zig.zon brings, and what is compiled into
        Ghostty's own objects under no name of its own."""
        said = {part.name.partition(" (in ")[0]: (part.version, part.licence, notices.flat(part.texts[0][1]))
                for part in self.archived()}
        for name, version, licence, words in (
                ("Ghostty (libghostty-vt)", None, "MIT", "mitchell hashimoto"),
                ("Highway", "1.2.0", "BSD-3-Clause", "copyright (c) the highway project authors"),
                ("simdutf", "9.0.0", "MIT", "copyright 2021 the simdutf authors"),
                ("Wuffs", "0.4.0-alpha.10", "Apache-2.0", "apache license"),
                ("uucode", "0.2.0", "MIT", "copyright (c) 2026 jacob sandlund"),
                ("Unicode's character tables", "", "Unicode-3.0", "copyright © 1991-2025 unicode, inc."),
                ("The UTF-8 decoder's tables", "", "MIT",
                 "copyright (c) 2008-2009 bjoern hoehrmann <bjoern@hoehrmann.de>"),
                ("Zig's standard library and compiler_rt", None, "MIT", "zig contributors")):
            with self.subTest(name):
                self.assertIn(name, said)
                self.assertIn(words, said[name][2])
                self.assertIn(licence, said[name][1])
                if version is not None:
                    self.assertEqual(said[name][0], version)
        self.assertEqual(len(said), 8, sorted(said))

    def test_another_ghostty_pin_fails_until_its_libraries_are_read_again(self):
        with mock.patch.object(notices, "LIBRARIES_READ_FOR", "0fa3d577a5"), self.assertRaises(SystemExit) as raised:
            self.archived()
        self.assertIn("build.zig.zon", str(raised.exception))

    def test_the_utf_8_decoders_tables_are_in_every_archive(self):
        """Hoehrmann's byte classes, which nothing else in an archive names."""
        classes = bytes([1] * 16 + [9] * 16 + [7] * 32 + [8] * 2 + [2] * 30 + [10] + [3] * 12 + [4] + [3] * 2 + [11]
                        + [6] * 3 + [5] + [8] * 11)
        for triple in notices.targets():
            self.assertIn(classes, (self.CRATE / "vendor" / triple / "libghostty-vt.a").read_bytes(), triple)

    def themes(self, d, *names):
        """A stand-in syntect whose dump holds the themes `names`."""
        dump = struct.pack("<Q", len(names)) + b"".join(struct.pack("<Q", len(n)) + n.encode() + b"\0" for n in names)
        Path(d, "assets").mkdir(exist_ok=True)
        Path(d, "assets/default.themedump").write_bytes(zlib.compress(dump))
        return notices.theme_parts(Path(d))

    def test_each_of_syntects_themes_has_its_authors_notice(self):
        base16 = ["base16-eighties.dark", "base16-mocha.dark", "base16-ocean.dark", "base16-ocean.light"]
        names = ["InspiredGitHub", "Solarized (dark)", "Solarized (light)", *base16]
        with tempfile.TemporaryDirectory() as d:
            said = {part.name: part for part in self.themes(d, *names)}
            for name, holder in (("InspiredGitHub", "Seth Lopez"), ("Solarized (dark)", "Ethan Schoonover"),
                                 ("Solarized (light)", "Ethan Schoonover"), *((name, "Chris Kempson") for name in base16)):
                with self.subTest(name):
                    part, = (part for listed, part in said.items() if name in listed)
                    self.assertIn(holder, part.texts[0][1])
                    self.assertEqual(part.licence, "MIT")
            for others in (names + ["Monokai"], names[1:], names[1:] + ["Monokai"]):
                with self.subTest(others), self.assertRaises(SystemExit) as raised:
                    self.themes(d, *others)
                self.assertIn("syntect", str(raised.exception))

    def others(self, *triples):
        with mock.patch.object(notices, "archived_parts", lambda *_: []), \
                mock.patch.object(notices, "lua_part", lambda _: []), \
                mock.patch.object(notices, "theme_parts", lambda _: []), \
                mock.patch.object(notices, "embedded_parts", lambda _: []):
            return notices.other_parts({"lua-src": [1], "syntect": [1], "two-face": [1]}, triples)

    def test_musl_and_llvm_are_in_every_targets_programs(self):
        """Zig's compiler_rt has mathematics ported from musl and functions
        ported from LLVM's, and is in the Mac's archive as in Linux's."""
        for triple in notices.targets():
            archive = (self.CRATE / "vendor" / triple / "libghostty-vt.a").read_bytes()
            for name in (b"__sinh", b"__powidf2"):
                self.assertIn(name, archive, triple)
        for triples in ([MAC], [LINUX], [LINUX, MAC]):
            with self.subTest(triples):
                only = {part.name.split()[0]: part.only for part in self.others(*triples)}
                self.assertEqual((only.get("musl"), only.get("LLVM's")), ("", ""))

    def test_musls_notices_were_read_for_the_zig_a_release_links_with(self):
        """Another Zig may bring another musl, whose notices nobody has read."""
        release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        zig = re.search(r"uses: mlugg/setup-zig@.*\n +with:\n +version: (\d+\.\d+)\.", release).group(1)
        head = (ROOT / "scripts/licences/musl-sources.txt").read_text(encoding="utf-8").partition("\n---")[0]
        self.assertIn(f"Zig {zig}.", head)

    def test_musl_carries_the_notices_its_copyright_file_leaves_in_the_sources(self):
        musl, = (part for part in self.others(LINUX) if part.name.startswith("musl"))
        said = "\n".join(text for _, text in musl.texts)
        for words in ("Rich Felker, et al.", "Developed at SunPro", "Developed at SunSoft",
                      "Copyright 2004 Sun Microsystems", "Copyright (c) 2005-2011 David Schultz",
                      "Copyright (c) 2001-2009 Ville Laurikari", "Copyright (c) 2008 Steven G. Kargl",
                      "Copyright (c) 2005 Bruce D. Evans and Steven G. Kargl", "Copyright (c) 2008 Stephen L. Moshier",
                      "Copyright (c) 2017-2018, Arm Limited", "Copyright (c) 2018, Arm Limited",
                      "Copyright (C) 2011 by Valentin Ochs", "Redistributions in binary form must reproduce"):
            self.assertIn(words, said)

    def test_each_of_musls_notices_is_there_once_with_its_holders_and_their_files(self):
        """A section is its holders' lines, each with its files indented below
        it, then an empty line and the words they share."""
        text = (ROOT / "scripts/licences/musl-sources.txt").read_text(encoding="utf-8")
        sections = text.split("\n" + "-" * 70 + "\n")[1:]
        self.assertTrue(sections)
        words, covers = [], {}
        for section in sections:
            head, _, body = section.partition("\n\n")
            # Comment marks and holders' lines aside, no two are alike.
            words.append(notices.flat(re.sub(r"(?m)^[ /*-]+|^.*copyright (\(c\) )?\d.*$|all rights reserved\.", "", body,
                                             flags=re.I)))
            self.assertRegex(head, r"\A(\S.*\n(    src/\S+:( \S+)+(\n|\Z))+)+\Z")
            holder = None
            for line in head.splitlines():
                if line.startswith("    "):
                    folder, _, names = line.strip().partition(": ")
                    covers.setdefault(holder, set()).update(f"{folder}/{name}" for name in names.split())
                else:
                    holder = line
        self.assertEqual(len(words), len(set(words)))
        self.assertNotIn("", words)
        for holder, files in (
                ("Copyright (c) 2001-2009 Ville Laurikari <vl@iki.fi>", ["src/regex/regcomp.c", "src/regex/tre.h"]),
                ("Copyright (c) 2008 Stephen L. Moshier <steve@moshier.net>", ["src/math/expl.c", "src/math/lgammal.c"]),
                ("Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.",
                 ["src/math/__cosl.c", "src/math/cbrtl.c", "src/math/lgammal.c"]),
                ("Copyright (c) 2008 Steven G. Kargl, David Schultz, Bruce D. Evans.",
                 ["src/math/__cosl.c", "src/math/__rem_pio2l.c", "src/math/__sinl.c", "src/math/__tanl.c"]),
                ("Copyright (c) 2005-2008 David Schultz <das@FreeBSD.ORG>", ["src/math/exp2l.c"]),
                ("Copyright (c) 2018, Arm Limited.", ["src/math/exp.c", "src/math/log.c", "src/math/pow.c"])):
            with self.subTest(holder):
                self.assertLessEqual(set(files), covers.get(holder, set()))

    def test_luas_notice_is_the_one_in_its_header(self):
        with tempfile.TemporaryDirectory() as d:
            header = Path(d, "lua-5.4.9/lua.h")
            header.parent.mkdir()
            stars = "*" * 78
            body = "".join(f"* {line}".rstrip() + "\n" for line in MIT.format("x").splitlines()[4:])
            header.write_text(f"/*\n** Lua\n*/\n#define X\n\n/{stars}\n* Copyright (C) 1994 Lua.org.\n*\n{body}{stars}/\n")
            part = notices.lua_part(Path(d))
            self.assertEqual((part.name, part.version), ("Lua", "5.4.9"))
            self.assertTrue(part.texts[0][1].startswith("Copyright (C) 1994 Lua.org.\n\nPermission"))
            header.write_text("#define X\n")
            with self.assertRaises(SystemExit):
                notices.lua_part(Path(d))

    def std(self, d, page, *names):
        docs = Path(d, "share/doc/rust/licenses")
        docs.mkdir(parents=True, exist_ok=True)
        for name in ("Apache-2.0", "LLVM-exception", "MIT", "Unicode-3.0"):
            (docs / f"{name}.txt").write_text(name)
        for file in ("COPYRIGHT-library.html", "COPYRIGHT.html"):
            (docs.parent / file).write_text(page)
        for name in ("std", *names):
            lib = Path(d, "lib/rustlib", LINUX, "lib", f"lib{name}-0a1b.rlib")
            lib.parent.mkdir(parents=True, exist_ok=True)
            lib.write_text("")
        return notices.std_parts(Path(d), "1.2.3", [LINUX], ALLOW)

    def test_the_standard_librarys_own_crates_have_theirs_from_the_toolchain(self):
        page = ('<h2 id="in-tree-files">In-tree files</h2><p><b>Copyright:</b> The Rust Project</p>'
                '<h2 id="out-of-tree-dependencies">Out</h2>'
                '<h3>📦 cfg-if-1.0.4</h3><p><b>License:</b> MIT OR Apache-2.0</p><p><b>Notices:</b>'
                f'<details><summary><code>LICENSE-APACHE</code></summary><pre>{APACHE}</pre></details>'
                f'<details><summary><code>LICENSE-MIT</code></summary><pre>{MIT.format("&#60;Alex&#62;")}</pre></details></p>'
                f'<h3>📦 miniz_oxide-0.8.9</h3><p><b>License:</b> MIT</p><summary>LICENSE</summary><pre>{MIT.format("M")}</pre>'
                '<h3>📦 anstream-1.0.0</h3><p><b>License:</b> MIT</p>')
        with tempfile.TemporaryDirectory() as d:
            rust, cfg_if, miniz = self.std(d, page, "cfg_if", "getopts", "miniz_oxide")
            self.assertEqual(rust.version, "1.2.3")
            self.assertIn("The Rust Project", rust.texts[0][1])
            self.assertEqual([name for name, _ in cfg_if.texts], ["LICENSE-MIT"])
            self.assertIn("<Alex>", cfg_if.texts[0][1])
            self.assertEqual((miniz.name.split(" ")[0], miniz.version), ("miniz_oxide", "0.8.9"))
            with self.assertRaises(SystemExit) as raised:
                self.std(d, page, "gimli")
            self.assertIn("gimli", str(raised.exception))

    def test_no_text_is_kept_that_nothing_uses(self):
        used = {file for _, file, _ in notices.NO_TEXT.values()}
        used |= set(re.findall(r'"([\w.-]+\.txt)"', (ROOT / "scripts/licence_notices.py").read_text(encoding="utf-8")))
        self.assertEqual({p.name for p in (ROOT / "scripts/licences").iterdir()}, used)

    def test_deny_toml_is_what_says_which_licences_are_allowed(self):
        found = notices.allowed()
        self.assertEqual(found[:2], ["MIT", "Apache-2.0"])
        self.assertIn("MPL-2.0", found)
        self.assertFalse([name for name in found if "GPL" in name or " " in name])


class Lua(unittest.TestCase):
    def test_spyc_builds_lua_5_4(self):
        """`lua_part` and UNLINKED's luajit-src hold for no other."""
        self.assertIn('mlua = { version = "0.12", features = ["lua54", "vendored"] }',
                      (ROOT / "Cargo.toml").read_text(encoding="utf-8"))


class CommandLine(unittest.TestCase):
    def test_what_a_program_embeds_is_the_file_and_the_same_each_time(self):
        """`spyc --licenses` prints it (build.rs, src/licences.rs)."""
        with tempfile.TemporaryDirectory() as d:
            out = Path(d, "dist/THIRD-PARTY-LICENSES")
            packed = []
            for when in (1, 2_000_000_000):
                with mock.patch("time.time", return_value=when):
                    notices.write(out, "© whose\n")
                packed.append(Path(d, "dist/THIRD-PARTY-LICENSES.gz").read_bytes())
            self.assertEqual(out.read_text(encoding="utf-8"), "© whose\n")
            self.assertEqual(gzip.decompress(packed[0]), out.read_bytes())
            self.assertEqual(*packed)

    def test_a_target_no_release_ships_is_refused(self):
        with mock.patch("sys.argv", ["x", "--out", "/dev/null", "--target", "x86_64-pc-windows-msvc"]), \
                contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            notices.main()


if __name__ == "__main__":
    unittest.main()
