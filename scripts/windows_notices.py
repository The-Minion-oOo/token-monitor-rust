"""Collect notices for the locked desktop application and pinned Tokscale scanner."""
import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path
import re
from shutil import copyfile
import subprocess
from xml.etree import ElementTree


ROOT = Path(__file__).resolve().parent.parent
TARGET = "x86_64-pc-windows-msvc"
LINUX = "x86_64-unknown-linux-gnu"
PLATFORMS = {
    TARGET: "Windows x64",
    "aarch64-apple-darwin": "macOS Apple silicon",
    "x86_64-apple-darwin": "macOS Intel",
    LINUX: "Linux x64",
}
FALLBACK = ROOT / "scripts/packaging/licenses"
SCANNER_COMMIT = "f939029b4bc8f48412127890c1b9297b83024a26"
SCANNER_LOCK = "821c524177a71f0d4b658e976b61be8e2b44ab0cceb2ccdfa467b14e0ed764af"
SUPPLEMENTS = {
    "clipboard-win": "clipboard-win-BSL.txt",
    "number_prefix": "number-prefix-MIT.txt",
    "uuid-simd": "simd-MIT.txt",
    "vsimd": "simd-MIT.txt",
}
APPLE_MIT = {
    "block2", "dispatch", "objc-sys", "objc2", "objc2-app-kit", "objc2-encode",
    "objc2-foundation",
}
LICENSE_FILE = re.compile(r"^(?:unlicen[cs]e|licen[cs]e|copying|copyright|notice|patents)(?:$|[.-])", re.I)


def command(*args, cwd):
    return subprocess.check_output(args, cwd=cwd, text=True, encoding="utf-8").strip()


def registry_packages(directory, package, target):
    features = ("--features", "linux-desktop") if target == LINUX and directory == ROOT else ()
    metadata = json.loads(command("cargo", "metadata", "--locked", "--format-version", "1",
                                  "--filter-platform", target, *features, cwd=directory))
    tree = command("cargo", "tree", "--locked", "--target", target, "-p", package,
                   "--edges", "normal,build", "--prefix", "none", "--format", "{p}",
                   *features, cwd=directory)
    versions = {tuple(line.split()[:2]) for line in tree.splitlines()}
    return [p for p in metadata["packages"] if p["source"] and (p["name"], "v" + p["version"]) in versions]


def texts(directory):
    return sorted(p for p in directory.rglob("*") if p.is_file() and LICENSE_FILE.match(p.name)
                  and p.suffix.lower() not in {".rs", ".c", ".h", ".toml", ".json"})


def content(path):
    raw = path.read_bytes()
    try:
        return raw.decode("utf-8-sig").strip()
    except UnicodeDecodeError:
        return raw.decode("latin1").strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--scanner-source", type=Path, required=True)
    parser.add_argument("--target", choices=PLATFORMS, default=TARGET)
    args = parser.parse_args()
    scanner = args.scanner_source.resolve()
    # Git may have checked out the lockfile with Windows line endings.
    lock = (scanner / "Cargo.lock").read_text(encoding="utf-8").encode()
    if hashlib.sha256(lock).hexdigest() != SCANNER_LOCK:
        parser.error("Tokscale Cargo.lock differs from the pinned source")

    rust_docs = Path(command("rustc", "--print", "sysroot", cwd=ROOT)) / "share/doc/rust"
    sections = [
        "Third-party software notices for " + PLATFORMS[args.target],
        "Tokscale source: https://github.com/Javis603/tokscale/tree/" + SCANNER_COMMIT,
        content(scanner / "LICENSE"),
        "Desktop CJK font subsets derived from Noto Sans CJK 2.004 (Copyright 2014–2021 Adobe).\n"
        "https://github.com/notofonts/noto-cjk/tree/523d033d6cb47f4a80c58a35753646f5c3608a78",
        content(ROOT / "src/desktop_locale/fonts/OFL.txt"),
        content(FALLBACK / "token-monitor-MIT.txt"),
        content(FALLBACK / "interface-icons.txt"),
        content(FALLBACK / "logos.txt"),
        "Cargo package source archives are linked below. For MPL-2.0 covered files, "
        "use the linked archive to obtain that version's source code.",
    ]
    documents = defaultdict(set)
    for p in texts(scanner / "crates"):
        documents[content(p)].add("Tokscale / " + p.relative_to(scanner).as_posix())
    for directory, package in [(ROOT, "token-monitor-rust"), (scanner, "tokscale-cli")]:
        sections.append(package + " dependencies")
        for item in sorted(registry_packages(directory, package, args.target),
                           key=lambda p: (p["name"], p["version"])):
            name, version = item["name"], item["version"]
            base = Path(item["manifest_path"]).parent
            files = texts(base)
            if name == "epaint_default_fonts":
                files.extend(sorted((base / "fonts").glob("*.txt")))
                # Copyright strings from the name tables of the embedded fonts.
                sections.append("NotoEmoji-Regular.ttf: Copyright 2013 Google Inc. All Rights Reserved.\n"
                                "Ubuntu-Light.ttf: Copyright 2011 Canonical Ltd. "
                                "Licensed under the Ubuntu Font Licence 1.0")
            if name == "khronos_api":
                for registry in sorted((base / "api/xml").glob("*.xml")):
                    header = ElementTree.parse(registry).findtext("comment")
                    if header and "copyright" in header.lower():
                        documents[header.strip()].add(f"{name} / {registry.name}")
            if not files:
                if name in SUPPLEMENTS:
                    files = [FALLBACK / SUPPLEMENTS[name]]
                elif name in APPLE_MIT and item["license"] == "MIT":
                    files = [FALLBACK / "apple-bindings-MIT.txt"]
                elif "Apache-2.0" in (item["license"] or ""):
                    files = [rust_docs / "licenses/Apache-2.0.txt"]
                else:
                    raise ValueError(f"Missing license text for {name} {version}")
            label = f"{name} {version}"
            authors = ", ".join(item["authors"])
            sections.append(f"{label} | {item['license']} | {authors}\n"
                            f"https://static.crates.io/crates/{name}/{name}-{version}.crate")
            for p in files:
                relative = p.relative_to(base).as_posix() if p.is_relative_to(base) else p.name
                documents[content(p)].add(f"{label} / {relative}")

    for document, sources in sorted(documents.items(), key=lambda pair: sorted(pair[1])):
        sections.append("\n".join(sorted(sources)) + "\n\n" + document)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text("\n\n".join(sections) + "\n", encoding="utf-8")
    # The standard library has its own inventory outside Cargo.lock.
    copyfile(rust_docs / "COPYRIGHT-library.html", args.output.with_name("RUST-LIBRARY-NOTICES.html"))
    scanner_docs = Path(command("rustc", "--print", "sysroot", cwd=scanner)) / "share/doc/rust"
    if scanner_docs != rust_docs and (scanner_docs / "COPYRIGHT-library.html").read_bytes() != (
            rust_docs / "COPYRIGHT-library.html").read_bytes():
        copyfile(scanner_docs / "COPYRIGHT-library.html", args.output.with_name("TOKSCALE-RUST-LIBRARY-NOTICES.html"))


if __name__ == "__main__":
    main()
