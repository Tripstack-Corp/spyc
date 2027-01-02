#!/usr/bin/env python3
"""THIRD-PARTY-LICENSES: the notices of everything built into spyc and spyc-jar.

    licence_notices.py --out FILE [--target TRIPLE]...

A release archive carries every target's programs, so the file covers all of
scripts/release-targets.toml unless --target names some.

What is built in, by `cargo metadata` for each target:
- a crate reached from spyc by normal dependencies alone. A proc-macro runs in
  the compiler, and a build- or dev-dependency in no program: none of them, nor
  what only they need, is listed;
- a build-dependency that carries C code for a build script to compile, as
  lua-src does. NATIVE names each crate with such code; one it doesn't name
  fails the program, so nobody has to notice a new one;
- what no crate says: the libraries in libghostty-vt's archive, those compiled
  into Ghostty's own objects there included, Lua, musl,
  Rust's standard library, the syntax definitions two-face embeds and
  syntect's themes.
cargo joins the features a build- or dev-dependency asks for with the
programs' own, so a few crates are listed that no program holds; none is left
out for it.

Each crate's texts come from its own source: its licence files, and any comment
that names a copyright holder they don't. Where none names a holder, the authors
its manifest names stand there. Where it offers a choice of
licences, the one taken is allowed by .config/deny.toml and has its text there.
A crate with no text fails the program, unless NO_TEXT says which file under
scripts/licences stands in and why.

Nothing is fetched: `cargo fetch --locked` first, on a machine without the
crates' sources. The same Cargo.lock and toolchain give the same bytes.

Beside FILE goes FILE.gz, which a build with SPYC_LICENCES set to it embeds for
`spyc --licenses` (build.rs).
"""

import argparse
from collections import namedtuple
import gzip
import hashlib
from html.parser import HTMLParser
import itertools
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import sys
import zlib

ROOT = Path(__file__).resolve().parent.parent
KEPT = ROOT / "scripts/licences"

# Every crate from the registry, built in or used by the build script of one
# that is, that holds C, C++, Objective-C or assembly source or a compiled
# archive, and whose code that is.
NATIVE = {
    "lua-src": "Lua, listed on its own",
    "mac-notification-sys": "its own",
    "signal-hook": "its own",
    "zstd-sys": "zstd, whose LICENSE is in the crate",
}
# A build script's crate whose C code goes into no program.
UNLINKED = {
    "cc": "it runs its C file through the compiler to learn which one it is",
    "luajit-src": "mlua's `vendored` brings it along, and its `lua54` builds lua-src",
}
NATIVE_SOURCE = {".a", ".asm", ".c", ".cc", ".cpp", ".cxx", ".lib", ".m", ".mm", ".o", ".s"}

# A crate that ships no licence text: the licence taken, the file under
# scripts/licences that holds its text, and why that is the text.
OBJC2 = ("MIT", "objc2.txt", "none of the objc2 repository's crates ships one, or a copyright line")
OBJC2_APACHE = ("Apache-2.0", "Apache-2.0.txt", OBJC2[2])
NUGINE = ("MIT", "nugine-simd.txt", "neither of the repository's crates ships one, or a copyright line")
NO_TEXT = {
    "base64-simd": NUGINE,
    "block2": OBJC2,
    "icy_sixel": ("Apache-2.0", "Apache-2.0.txt", "its README names the two licences and it ships neither"),
    "mac-notification-sys": ("Apache-2.0", "Apache-2.0.txt", "its manifest names the two licences and it ships neither"),
    "mlua-sys": ("MIT", "mlua.txt", "the text is mlua's, of the same repository"),
    "objc2": OBJC2,
    "objc2-app-kit": OBJC2_APACHE,
    "objc2-core-foundation": OBJC2_APACHE,
    "objc2-core-graphics": OBJC2_APACHE,
    "objc2-core-services": OBJC2_APACHE,
    "objc2-encode": OBJC2,
    "objc2-foundation": OBJC2,
    "objc2-io-kit": OBJC2_APACHE,
    "quantette": ("Apache-2.0", "Apache-2.0.txt", "its manifest names the two licences and it ships neither"),
    "siphasher": ("Apache-2.0", "Apache-2.0.txt", "its COPYING names the two licences and it ships neither"),
    "vsimd": NUGINE,
}

# libghostty-vt.a's members (scripts/vendor-ghostty.sh), and whose code each is.
ARCHIVED = {
    "abort.o": "Highway",
    "base64.o": "Ghostty",
    "codepoint_width.o": "Ghostty",
    "compiler_rt.o": "Zig",
    "ghostty-vt-static_zcu.o": "Ghostty",
    "highway_zcu.o": "Ghostty",
    "index_of.o": "Ghostty",
    "per_target.o": "Highway",
    "simdutf.o": "simdutf",
    "targets.o": "Highway",
    "vt.o": "Ghostty",
    "wuffs-v0.4.o": "Wuffs",
}
# Compiled into Ghostty's own members, which don't name them. uucode is in its
# build.zig.zon as "MIT AND Unicode-3.0", and its licence names Hoehrmann's too;
# the UTF-8 decoder's tables are in every archive byte for byte.
IN_GHOSTTY = {"uucode", "Unicode", "Hoehrmann"}
# The pin these lists and the libraries' versions below hold for; another one
# fails the program until its build.zig.zon and those under pkg/ are read.
LIBRARIES_READ_FOR = "108cacb17e"

# The themes in syntect's assets/default.themedump, by the names it has them
# under, and whose they are. src/dumps.rs links InspiredGitHub's repository, and
# each Base16 theme names Chris Kempson; the two Solarized ones name nobody.
THEMES = [
    ("Base16 themes", ("base16-eighties.dark", "base16-mocha.dark", "base16-ocean.dark", "base16-ocean.light"),
     "https://github.com/chriskempson/base16-textmate", "base16.txt"),
    ("InspiredGitHub theme", ("InspiredGitHub",), "https://github.com/sethlopezme/InspiredGitHub.tmtheme",
     "inspired-github.txt"),
    ("Solarized themes", ("Solarized (dark)", "Solarized (light)"), "https://github.com/altercation/solarized",
     "solarized.txt"),
]

# The standard library's own crates, which its in-tree notice covers.
STD_IN_TREE = {"alloc", "compiler_builtins", "core", "panic_abort", "panic_unwind", "proc_macro", "profiler_builtins",
               "rustc_std_workspace_alloc", "rustc_std_workspace_core", "rustc_std_workspace_std", "std",
               "std_detect", "sysroot", "test", "unwind"}
# In its directory, but only for `test` and `proc_macro`, which no program links.
STD_UNLINKED = {"getopts", "rustc_literal_escaper"}

# Words found in a licence's text and in no other's, spaces and case aside.
MARKS = {
    "Apache-2.0": ["apache license", "terms and conditions for use, reproduction"],
    "BSL-1.0": ["boost software license - version 1.0"],
    "CC0-1.0": ["cc0 1.0 universal"],
    "GPL": ["gnu general public license", "terms and conditions"],
    "LLVM-exception": ["llvm exceptions to the apache 2.0 license"],
    "MIT": ["permission is hereby granted, free of charge, to any person obtaining", "the software is provided"],
    "MPL-2.0": ["mozilla public license", "covered software"],
    "Unicode-3.0": ["unicode license v3"],
    "Unlicense": ["this is free and unencumbered software"],
    "Zlib": ["altered source versions must be plainly marked"],
}
# The first that a crate offers is taken, then deny.toml's others in its order.
PREFERRED = ["MIT", "Apache-2.0"]

NAMED = re.compile(r"(un)?licen[cs]e|copying|copyright|notice|authors", re.I)
# A line that names a copyright holder, and the holder, up to what follows it:
# after a year or a sign, or as a name of two capitalized words.
HOLDER = re.compile(r"(?:copyright|\(c\)|©)[\s,:]*(?:(?:\(c\)|©|ⓒ|by|\[?\d{1,2}/\d{4}|\[?\d{4}\]?|present)[\s,.;–-]*)+"
                    r"(?:the )?\[?([^\W\d_][^]<(,.\n]*)"
                    r"|(?-i:[Cc]opyright )(?!(?-i:Licen[cs]e|Notice|Holder|Owner|Law|Act)\b)"
                    r"((?-i:[A-Z][\w'-]+ [A-Z])[^<(,.\n]*)", re.I)
# A further holder on that line: another name of two capitalized words.
AND_HOLDER = re.compile(r",\s+(?:and )?(?!All Rights)([A-Z][\w'-]+ [A-Z][\w'-]+)")
COMMENT = re.compile(r"/\*.*?\*/|(?:^[ \t]*//[^\n]*\n)+", re.S | re.M)
COMMENTED = {".c", ".cc", ".cpp", ".h", ".hpp", ".m", ".mm", ".rs", ".s"}
NOT_BUILT = {"benches", "compare", "doc", "docs", "examples", "fuzz", "target", "test", "testdata", "testing-tools",
             "tests"}
SOURCE_CODE = {".bin", ".c", ".go", ".h", ".html", ".json", ".py", ".rs", ".sh", ".toml", ".yml"}

# One thing built in: `texts` is [(file name, text)], `only` the targets that
# have it when that isn't every one.
Part = namedtuple("Part", "name version licence url texts only", defaults=("",))


def fail(why):
    sys.exit(f"licence_notices: {why}")


def read(path):
    data = path.read_bytes()
    try:
        return data.decode("utf-8-sig")
    except UnicodeDecodeError:
        return data.decode("latin-1")


def flat(text):
    return " ".join(text.lower().split())


def licences_in(text):
    """The licences whose whole text `text` holds."""
    text = flat(text)
    found = {name for name, marks in MARKS.items() if all(mark in text for mark in marks)}
    if "redistributions in binary form must reproduce" in text:
        found.add("BSD-3-Clause" if "endorse or promote" in text else "BSD-2-Clause")
    if re.search(r"permission to use, copy, modify,? and(/or)? distribute this software", text):
        found.add("ISC" if "provided that the above copyright notice" in text else "0BSD")
    return found


def allowed():
    """The licences .config/deny.toml allows, the preferred ones first."""
    text = read(ROOT / ".config/deny.toml").split("\n[licenses]\n", 1)[1]
    listed = re.findall(r'^\s*"([^"]+)"', re.search(r"^allow = \[\n(.*?)^\]", text, re.M | re.S).group(1), re.M)
    return [name for name in PREFERRED if name in listed] + [name for name in listed if name not in PREFERRED]


def ways(expression):
    """Every way to satisfy an SPDX expression: each a set of licences."""
    words = re.findall(r"[()]|[^\s()]+", expression.replace("/", " OR "))

    def one():
        word = words.pop(0)
        if word == "(":
            inside = either()
            words.pop(0)
            return inside
        if words[:1] == ["WITH"]:
            word = f"{word} {words.pop(0)} {words.pop(0)}"
        return [frozenset([word])]

    def every():
        found = one()
        while words[:1] == ["AND"]:
            words.pop(0)
            found = [a | b for a, b in itertools.product(found, one())]
        return found

    def either():
        found = every()
        while words[:1] == ["OR"]:
            words.pop(0)
            found += every()
        return found

    try:
        found = either()
    except IndexError:
        words = ["cut short"]
    if words:
        raise ValueError(f"can't read the licence expression {expression!r}")
    return found


def files_under(at):
    """The files of a crate that could be in a program, as paths within it."""
    for where, directories, files in os.walk(at):
        directories[:] = sorted(d for d in directories if d.lower() not in NOT_BUILT and not d.startswith("."))
        for name in sorted(files):
            yield (Path(where) / name).relative_to(at)


def taken_of(expression, held, allow):
    """The way to satisfy `expression` that deny.toml allows and whose texts
    are all in `held`, the most preferred of several, or None."""
    possible = [way for way in ways(expression) if way <= set(allow) and way <= held]
    return min(possible, key=lambda way: (len(way), sorted(map(allow.index, way))), default=None)


def held_texts(at, named=None):
    """The licence files of the crate at `at`, the one `named` by its manifest
    among them: each one's path, text and licences, and whether it is the
    crate's own, or of code it has from others."""
    held = []
    for path in files_under(at):
        if path == named or (any(map(NAMED.match, path.parts)) and path.suffix.lower() not in SOURCE_CODE):
            text = read(at / path)
            own = path == named or len(path.parts) == 1 or bool(NAMED.match(path.parts[0]))
            held.append((path, text, licences_in(text), own))
    return held


def crate_texts(held, expression, allow):
    """The licence taken of `expression` and the texts of `held` that go with
    it, or None where they lack one."""
    taken = taken_of(expression, set().union(*(found for _, _, found, own in held if own)), allow)
    if not taken:
        return None
    # Left out: the text of an offered licence that isn't taken, and, for code
    # from others, of one that isn't allowed (zstd is BSD or GPL).
    offered = {"GPL" if "GPL" in name else name for name in set().union(*ways(expression))}
    texts = [(path.as_posix(), text) for path, text, found, own in held
             if not found or found & taken or (not found <= offered if own else found & set(allow))]
    return " AND ".join(sorted(taken)), texts


def holders(text):
    """The copyright holders that `text` names, each as `flat` has it."""
    found = []
    for named in HOLDER.finditer(text):
        found.append(re.split(r" see the | all rights|\*/", flat(named[1] or named[2]))[0].strip())
        found += map(flat, AND_HOLDER.findall(text[named.end():].partition("\n")[0]))
    return found


def left_out_holders(at, held, texts):
    """The copyright lines of the README of the crate at `at` and of the licence
    files in `held` that aren't among `texts`, of holders none of those names:
    a crate under a choice of licences may name its authors in one alone."""
    said = flat("\n".join(text for _, text in texts))
    kept = {name for name, _ in texts}
    found = []
    readme = [(Path(p.name), read(p), set(), True) for p in sorted(at.glob("README*")) if p.is_file()]
    for path, text, licences, own in held + readme:
        # The GPL's own text has a copyright line, of whoever wrote the GPL.
        if not own or path.as_posix() in kept or "GPL" in licences:
            continue
        lines = [line.strip() for line in text.splitlines() if any(holder not in said for holder in holders(line))]
        if lines:
            found.append((f"{path.as_posix()}, its copyright lines", "\n".join(lines) + "\n"))
            said += " " + flat("\n".join(lines))
    return found


def source_notices(at, texts):
    """The comments in the source of the crate at `at` that name a copyright
    holder none of its `texts` does: code it has from others. One for each
    holder, as (path, text)."""
    said = flat("\n".join(text for _, text in texts))
    found = []
    for path in files_under(at):
        if path.suffix.lower() not in COMMENTED:
            continue
        source = read(at / path).replace("\r\n", "\n")
        if not HOLDER.search(source):
            continue
        for comment in COMMENT.findall(source):
            if any(holder not in said for holder in holders(comment)):
                lines = [re.sub(r"^\s*(//[/!]?|/\*+!?|\*+/?)? ?", "", line) for line in comment.splitlines()]
                text = "\n".join(lines).replace("*/", "").strip("\n") + "\n"
                found.append((path.as_posix(), text))
                said += " " + flat(text)
    return found


def linked(metadata):
    """The packages built into the programs, of one target's metadata, and the
    build-dependencies that carry C code for a build script to compile."""
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}

    def turned_on(at, name, kind):
        """Whether the package at `at` really has its dependency on `name`. An
        optional one is in cargo's graph for a mere `name?/feature` too, which
        turns on nothing."""
        features = packages[at]["features"]
        asked = {entry for on in nodes[at]["features"] for entry in [on, *features.get(on, [])]}
        for dep in packages[at]["dependencies"]:
            key = dep["rename"] or dep["name"]
            if (dep["name"], dep["kind"]) == (name, kind) and (
                    not dep["optional"] or {key, f"dep:{key}"} & asked or any(a.startswith(f"{key}/") for a in asked)):
                return True
        return False

    def needs(at, kind):
        for dep in nodes[at]["deps"]:
            to = packages[dep["pkg"]]
            macro = any("proc-macro" in t["kind"] for t in to["targets"])
            if not macro and any(k["kind"] == kind for k in dep["dep_kinds"]) and turned_on(at, to["name"], kind):
                yield dep["pkg"]

    def reach(start):
        found, left = set(), list(start)
        while left:
            at = left.pop()
            if at not in found:
                found.add(at)
                left.extend(needs(at, None))
        return found

    roots = [p["id"] for p in metadata["packages"] if p["name"] == "spyc" and p["id"] in metadata["workspace_members"]]
    if len(roots) != 1:
        fail("cargo metadata has no one spyc")
    inside = reach(roots)
    for_scripts = reach(dep for at in inside for dep in needs(at, "build")) - inside
    return [packages[at] for at in inside], [packages[at] for at in for_scripts]


def has_native_source(at):
    return any(path.suffix.lower() in NATIVE_SOURCE for path in files_under(at))


def crate_parts(metadata_by_target, allow):
    """Each crate built in, and where each is in the registry, by name."""
    have, on = {}, {}
    wrong = []
    for target, metadata in metadata_by_target.items():
        inside, for_scripts = linked(metadata)
        for package in inside + for_scripts:
            if package["id"] in metadata["workspace_members"]:
                continue
            at = Path(package["manifest_path"]).parent
            native = package["name"] not in UNLINKED and has_native_source(at)
            if native and package["name"] not in NATIVE:
                wrong.append(f"{package['name']} {package['version']} holds C code or a compiled archive: "
                             "say in NATIVE whose it is")
            if package in for_scripts and not native:
                continue
            have[package["id"]] = package
            on.setdefault(package["id"], []).append(target)
    parts, places = [], {}
    for key, package in have.items():
        name, version, expression = package["name"], package["version"], package["license"]
        at = Path(package["manifest_path"]).parent
        places.setdefault(name, []).append(at)
        if not expression:
            wrong.append(f"{name} {version} names no licence")
            continue
        named = package.get("license_file") and Path(package["license_file"])
        try:
            held = held_texts(at, named)
            found = crate_texts(held, expression, allow)
        except ValueError as e:
            wrong.append(f"{name} {version}: {e}")
            continue
        if name in NO_TEXT:
            taken, kept, _ = NO_TEXT[name]
            if found:
                wrong.append(f"{name} {version} has its text now: take it out of NO_TEXT")
            if frozenset([taken]) not in ways(expression) or taken not in allow:
                wrong.append(f"{name} {version}: NO_TEXT takes {taken}, which {expression!r} or deny.toml doesn't offer")
            found = taken, [(f"spyc's scripts/licences/{kept}", read(KEPT / kept))]
            found[1].extend((path.as_posix(), text) for path, text, whole, _ in held if not whole)
        if not found:
            wrong.append(f"{name} {version} has no text of an allowed licence of {expression!r}")
            continue
        taken, texts = found
        texts = texts + left_out_holders(at, held, texts)
        texts = texts + source_notices(at, texts)
        if package["authors"] and not any(holders(text) for _, text in texts):
            texts.append(("the authors in its Cargo.toml",
                          "This crate's licence files and comments name no copyright holder. Its Cargo.toml\n"
                          "names as authors:\n" + "\n".join(package["authors"]) + "\n"))
        licence = expression if taken == expression else f"{expression}; taken: {taken}"
        url = f"https://crates.io/crates/{name}/{version}" if package["source"] else package["repository"]
        parts.append(Part(name, version, licence, url, texts, only(on[key], metadata_by_target)))
    gone = NO_TEXT.keys() - {package["name"] for package in have.values()}
    if gone and set(metadata_by_target) == set(targets()):
        wrong.append(f"NO_TEXT names crates that aren't built in: {', '.join(sorted(gone))}")
    if wrong:
        fail("\n  ".join(sorted(set(wrong))))
    return parts, places


def only(on, every):
    return "" if len(on) == len(every) else ", ".join(sorted(on))


def members(archive):
    """The names of the files in a static archive, GNU's or BSD's."""
    data = archive.read_bytes()
    names, long_names, at = set(), b"", 8
    while at < len(data):
        name, size = data[at:at + 16].rstrip(), int(data[at + 48:at + 58])
        body = data[at + 60:at + 60 + size]
        at += 60 + size + size % 2
        if name == b"//":
            long_names = body
        elif name.startswith(b"#1/"):
            names.add(body[:int(name[3:])].rstrip(b"\0"))
        elif re.fullmatch(rb"/\d+", name):
            start = int(name[1:])
            names.add(long_names[start:long_names.index(b"/\n", start)])
        elif name != b"/":
            names.add(name.rstrip(b"/"))
    return {name.decode() for name in names if not name.startswith(b"__.SYMDEF")}


def archived_parts(crate, triples):
    """What the vendored libghostty-vt archives hold."""
    whose = set()
    for triple in triples:
        found = members(crate / "vendor" / triple / "libghostty-vt.a")
        if not found or found - ARCHIVED.keys():
            fail(f"{triple}/libghostty-vt.a holds {sorted(found - ARCHIVED.keys())}: say in ARCHIVED whose code that is")
        whose |= {ARCHIVED[name] for name in found}
    if "Ghostty" in whose:
        whose |= IN_GHOSTTY
    pin = re.search(r'GHOSTTY_COMMIT: &str = "(\w+)"', read(crate / "src/pin.rs")).group(1)
    if not pin.startswith(LIBRARIES_READ_FOR):
        fail(f"Ghostty's pin is {pin[:10]}, not {LIBRARIES_READ_FOR}: read in its build.zig.zon which libraries it has, "
             "their versions and licences, then change LIBRARIES_READ_FOR")
    known = {
        "Ghostty": Part("Ghostty (libghostty-vt)", pin[:10], "MIT", "https://github.com/ghostty-org/ghostty",
                        [("LICENSE", read(crate / "LICENSE-ghostty"))]),
        "Highway": Part("Highway (in libghostty-vt)", "1.2.0", "Apache-2.0 OR BSD-3-Clause; taken: BSD-3-Clause",
                        "https://github.com/google/highway", [("LICENSE-BSD3", read(KEPT / "highway.txt"))]),
        "simdutf": Part("simdutf (in libghostty-vt)", "9.0.0", "Apache-2.0 OR MIT; taken: MIT",
                        "https://github.com/simdutf/simdutf", [("LICENSE-MIT", read(KEPT / "simdutf.txt"))]),
        "Wuffs": Part("Wuffs (in libghostty-vt)", "0.4.0-alpha.10", "Apache-2.0 OR MIT; taken: Apache-2.0",
                      "https://github.com/google/wuffs", [("LICENSE-APACHE", read(KEPT / "Apache-2.0.txt"))]),
        "uucode": Part("uucode (in libghostty-vt)", "0.2.0", "MIT", "https://github.com/jacobsandlund/uucode",
                       [("LICENSE.md", read(KEPT / "uucode.txt"))]),
        "Unicode": Part("Unicode's character tables (in libghostty-vt, and in crates made from them)", "", "Unicode-3.0",
                        "https://www.unicode.org/Public/", [("uucode's licenses/LICENSE_unicode", read(KEPT / "unicode.txt"))]),
        "Hoehrmann": Part("The UTF-8 decoder's tables (in libghostty-vt, and in bstr)", "", "MIT",
                          "https://bjoern.hoehrmann.de/utf-8/decoder/dfa/",
                          [("uucode's licenses/LICENSE_Bjoern_Hoehrmann", read(KEPT / "hoehrmann.txt"))]),
        "Zig": Part("Zig's standard library and compiler_rt (in libghostty-vt)", read(crate / "REQUIRED_ZIG").strip(),
                    "MIT", "https://ziglang.org", [("LICENSE", read(KEPT / "zig.txt"))]),
    }
    return [known[name] for name in sorted(whose)]


def lua_part(crate):
    """Lua 5.4, whose notice is the comment that ends its lua.h."""
    found = sorted(crate.glob("lua-5.4.*/lua.h"))
    if len(found) != 1:
        fail(f"lua-src has {len(found)} copies of Lua 5.4, not one")
    notice = re.search(r"^/\*{70,}\n(\* Copyright \(C\).*?)^\*{70,}/", read(found[0]), re.M | re.S)
    if not notice or "MIT" not in licences_in(re.sub(r"^\* ?", "", notice.group(1), flags=re.M)):
        fail("lua-src's lua.h doesn't end with Lua's notice")
    text = re.sub(r"^\* ?", "", notice.group(1), flags=re.M)
    return Part("Lua", found[0].parent.name[len("lua-"):], "MIT", "https://www.lua.org", [("lua.h", text)])


def embedded_parts(crate):
    """The syntax definitions and themes in two-face, whose notices it keeps
    as syntect dumps them: bincode, deflated."""
    data = zlib.decompress((crate / "generated/acknowledgements_full.bin").read_bytes())
    at = 0

    def number(form):
        nonlocal at
        at += struct.calcsize(form)
        return struct.unpack_from(form, data, at - struct.calcsize(form))[0]

    def string():
        nonlocal at
        size = number("<Q")
        at += size
        return data[at - size:at].decode()

    parts = []
    for _ in ("syntaxes", "themes"):
        for _ in range(number("<Q")):
            number("<I")
            text, path = string(), string()
            place, _, name = path.rpartition("/")
            parts.append(Part(f"two-face's {place}", "", "as its text says", "", [(name, text)]))
    if at != len(data) or not parts:
        fail("two-face's acknowledgements aren't in the form this reads")
    return parts


def theme_parts(crate):
    """The themes in syntect, whose notices it doesn't keep. Its dump of them,
    bincode, deflated, starts with how many there are."""
    data = zlib.decompress((crate / "assets/default.themedump").read_bytes())
    names = [name for _, names, _, _ in THEMES for name in names]
    lost = [name for name in names if struct.pack("<Q", len(name)) + name.encode() not in data]
    count, = struct.unpack_from("<Q", data)
    if lost or count != len(names):
        fail(f"syntect holds {count} themes, not the {len(names)} of THEMES"
             + (f", and not {', '.join(lost)}" if lost else "") + ": say in THEMES whose each is")
    return [Part(f"{what} (in syntect: {', '.join(names)})", "", "MIT", url, [("LICENSE", read(KEPT / kept))])
            for what, names, url, kept in THEMES]


class Notices(HTMLParser):
    """Rust's COPYRIGHT-library.html: `in_tree`, the text of its part on the
    library's own files, and `crates`, each other crate's licence and texts."""

    def __init__(self, text):
        super().__init__()
        self.crates, self.in_tree = {}, []
        self.section = self.crate = self.file = None
        self.said = ""
        self.feed(text)

    def named(self, library):
        """The crates of a compiled `library`'s name, whose `_` may be a `-`."""
        return [(name, version, crate) for (name, version), crate in self.crates.items()
                if name.replace("-", "_") == library]

    def handle_starttag(self, tag, attrs):
        if tag == "h2":
            self.section = dict(attrs).get("id")
        if tag in ("h3", "p", "summary", "pre"):
            self.said = ""

    def handle_data(self, data):
        self.said += data

    def handle_endtag(self, tag):
        said = self.said
        if tag == "h3":
            name, version = re.fullmatch(r"\W*([\w-]+?)-(\d+\..*)", said.strip()).groups()
            self.crate = self.crates.setdefault((name, version), {"licence": "", "texts": []})
        elif tag == "summary":
            self.file = said.strip()
        elif tag == "pre" and self.crate:
            self.crate["texts"].append((self.file, said))
            self.said = ""
        elif tag == "p" and self.crate and "License:" in said:
            self.crate["licence"] = said.split("License:")[1].strip()
        elif tag == "p" and self.section == "in-tree-files" and flat(said):
            self.in_tree.append(" ".join(said.split()))


def std_parts(sysroot, version, triples, allow):
    """Rust's standard library, and the crates it is built with."""
    docs = sysroot / "share/doc/rust"
    library = Notices(read(docs / "COPYRIGHT-library.html"))
    whole = None
    if not library.in_tree:
        fail("Rust's COPYRIGHT-library.html has no part on the library's own files")
    about = "\n".join(library.in_tree)
    texts = [("COPYRIGHT-library.html, in-tree files", about)]
    for name in ("Apache-2.0", "LLVM-exception", "MIT", "Unicode-3.0"):
        texts.append((f"licenses/{name}.txt", read(docs / f"licenses/{name}.txt")))
    parts = [Part("Rust's standard library", version, "MIT OR Apache-2.0, and as its notice says",
                  "https://github.com/rust-lang/rust", texts)]
    on = {}
    for triple in triples:
        found = {re.match(r"lib(\w+)-\w+\.rlib", p.name).group(1)
                 for p in (sysroot / "lib/rustlib" / triple / "lib").glob("lib*.rlib")}
        if "std" not in found:
            fail(f"the toolchain has no standard library for {triple}: rustup target add {triple}")
        for name in found - STD_IN_TREE - STD_UNLINKED:
            on.setdefault(name, []).append(triple)
    for name in sorted(on):
        held = library.named(name)
        if not held:
            # The library's own page leaves out what its `backtrace` needs; the
            # whole toolchain's has it, at every version used anywhere in it.
            whole = whole or Notices(read(docs / "COPYRIGHT.html"))
            held = whole.named(name)
        if not held:
            fail(f"Rust's notices have none for {name}, which its standard library is built with")
        texts = []
        for *_, crate in held:
            files = [(file, text, licences_in(text)) for file, text in crate["texts"]]
            taken = taken_of(crate["licence"], set().union(*(found for _, _, found in files)), allow)
            texts += [(file, text) for file, text, found in files if taken and found & taken]
        if not texts:
            fail(f"Rust's notices have no text for {name}, which its standard library is built with")
        parts.append(Part(f"{held[0][0]} (in Rust's standard library)", held[0][1] if len(held) == 1 else "", held[0][2]["licence"],
                          f"https://crates.io/crates/{held[0][0]}", texts, only(on[name], triples)))
    return parts


def other_parts(places, triples):
    """What no crate's own files say."""
    parts = archived_parts(ROOT / "crates/spyc-vt-sys", triples)
    for name, make in (("lua-src", lua_part), ("syntect", theme_parts), ("two-face", embedded_parts)):
        if len(places.get(name, [])) != 1:
            fail(f"{name} is built in {len(places.get(name, []))} times, not once")
        made = make(places[name][0])
        parts += made if isinstance(made, list) else [made]
    parts.append(Part("trash (parts of src/fs/trash.rs)", "5.4.2", "MIT", "https://github.com/Byron/trash-rs",
                      [("LICENSE-trash", read(ROOT / "src/fs/trash/LICENSE-trash"))]))
    # Zig's compiler_rt, in every target's libghostty-vt, has mathematics ported
    # from musl and functions ported from LLVM's compiler-rt. Which of musl's files
    # a program has isn't known here, so the notices of all of them are included.
    parts.append(Part("musl (Linux's C library, and in Zig's compiler_rt)", "", "MIT, and as its COPYRIGHT says",
                      "https://musl.libc.org",
                      [("COPYRIGHT", read(KEPT / "musl.txt")),
                       ("spyc's scripts/licences/musl-sources.txt", read(KEPT / "musl-sources.txt"))]))
    parts.append(Part("LLVM's libunwind (on Linux) and compiler-rt (in Zig's compiler_rt)", "",
                      "Apache-2.0 WITH LLVM-exception", "https://llvm.org", [("LICENSE.TXT", read(KEPT / "llvm.txt"))]))
    return parts


def render(parts, triples):
    parts = sorted(set((p.name, p.version, p.licence, p.url, tuple(p.texts), p.only) for p in parts),
                   key=lambda p: (p[0].lower(), p))
    parts = [Part(*p) for p in parts]
    numbers, texts, covers = {}, [], []
    listed = []
    for part in parts:
        mine = []
        for file, text in part.texts:
            key = flat(text)
            if key not in numbers:
                numbers[key] = len(texts)
                lines = [line.rstrip() for line in text.replace("\r\n", "\n").replace("\f", "\n").split("\n")]
                texts.append("\n".join(lines).strip("\n"))
                covers.append([])
            number = numbers[key]
            label = f"{part.name} {part.version}".strip()
            if number + 1 not in mine:
                mine.append(number + 1)
                covers[number].append(f"{label}: {file}")
        lines = [f"{part.name} {part.version}".strip(), f"    Licence: {part.licence}"]
        lines += [f"    Source: {part.url}"] if part.url else []
        lines += [f"    Only in: {part.only}"] if part.only else []
        lines += [f"    Text: {', '.join(map(str, sorted(mine)))}"]
        listed.append("\n".join(lines))
    rule = "=" * 78
    head = (f"What others wrote that is built into spyc and spyc-jar for\n{', '.join(sorted(triples))}.\n\n"
            "spyc's own licence is in LICENSE. Each part below names its licence, where its\n"
            "source is, and the numbers of its texts, which follow the list. Where a part\n"
            "offers a choice of licences, \"taken\" is the one it is used under.\n\n"
            # `release_archives.py pack` compares it, so an old file isn't shipped.
            f"The crates are those of Cargo.lock {hashlib.sha256((ROOT / 'Cargo.lock').read_bytes()).hexdigest()}\n"
            "(its SHA-256).\n")
    if any("independent jpeg group" in key for key in numbers):
        # What its licence asks the documentation of a program without source to say.
        head += "\nThis software is based in part on the work of the Independent JPEG Group.\n"
    out = [head, f"{rule}\nPARTS\n{rule}\n", "\n\n".join(listed) + "\n", f"{rule}\nTEXTS\n{rule}\n"]
    for number, (text, whose) in enumerate(zip(texts, covers), 1):
        out.append(f"{rule}\nText {number}, of:\n" + "\n".join(f"  {name}" for name in whose) + f"\n{rule}\n\n{text}\n")
    # By its last line `release_archives.py` knows that the file is whole.
    return "\n".join(out) + f"\n{rule}\nEND\n"


def targets():
    """Every target a release ships, by its triple."""
    text = read(ROOT / "scripts/release-targets.toml")
    return re.findall(r'^[\w-]+ = "([\w-]+)"$', text, re.M)


def said_by(*command):
    r = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
    if r.returncode:
        fail(f"{' '.join(command)}: {r.stderr.strip()}")
    return r.stdout


def write(out, text):
    """Writes `text` to `out`, and gzipped beside it; the size of that."""
    data = text.encode()
    # No time in it, so the same text gives the same bytes.
    packed = gzip.compress(data, 9, mtime=0)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(data)
    out.with_name(out.name + ".gz").write_bytes(packed)
    return len(packed)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--out", required=True)
    parser.add_argument("--target", action="append", choices=targets(), help="a triple; every shipped one if none")
    args = parser.parse_args()
    triples = sorted(set(args.target or targets()))
    metadata = {triple: json.loads(said_by("cargo", "metadata", "--locked", "--offline", "--format-version", "1",
                                           "--filter-platform", triple)) for triple in triples}
    allow = allowed()
    parts, places = crate_parts(metadata, allow)
    parts += other_parts(places, triples)
    parts += std_parts(Path(said_by("rustc", "--print", "sysroot").strip()), said_by("rustc", "--version").split()[1],
                       triples, allow)
    text = render(parts, triples)
    packed = write(Path(args.out), text)
    print(f"{args.out}: {len(parts)} parts, {len(text.encode()) / 1e3:.0f} KB, {packed / 1e3:.0f} KB gzipped")


if __name__ == "__main__":
    main()
