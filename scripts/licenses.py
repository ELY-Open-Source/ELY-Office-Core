"""Audit the locked licences and write SPDX 2.3 documents and third-party notices offline."""

import argparse
from hashlib import sha1, sha256
from html.parser import HTMLParser
from io import BytesIO
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tarfile
import tomllib
from datetime import datetime, timezone
from urllib.parse import quote
from uuid import NAMESPACE_URL, uuid5

from release_imports import check_imports

ROOT = Path(__file__).resolve().parents[1]
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
REPOSITORY = "https://github.com/ELY-Open-Source/ELY-Office-Core"
CANDIDATE = re.compile(r"licen[sc]e|copying|copyright|notice|unlicense|authors|patents|(^|[-_.])ofl", re.I)
RESOURCE = re.compile(
    r"\.(ttf|otf|ttc|woff2?|mp[34]|m4[av]|mov|webm|ogg|wav|aac|png|jpe?g|gif|webp|tiff?|bmp|svg|emf|wmf|ico|"
    r"pdf|docx?|dotx?|xlsx?|xltx?|pptx?|potx?|od[tsp]|ot[tsp]|rtf|icc|icm|dic|aff|bin|dat|zip|gz|a|lib|dll|so|dylib)$",
    re.I,
)
DATA = re.compile(r"\.(csv|tsv)$", re.I)
COPY = "permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated"
MIT_NOTICE = "the above copyright notice and this permission notice"
BSD = "redistribution and use in source and binary forms, with or without modification, are permitted"
USE = "permission to use, copy, modify, and/or distribute this software for any purpose"
UNICODE = "obtaining a copy of the unicode data files and any associated documentation"
ENDORSE = re.compile(r"endorse or promote products")
MARKS = {
    "MIT": lambda t: COPY in t and MIT_NOTICE in t,
    "MIT-0": lambda t: COPY in t and MIT_NOTICE not in t,
    "Apache-2.0": lambda t: "apache license version 2.0, january 2004" in t,
    "Apache-2.0 WITH LLVM-exception": lambda t: "llvm exceptions to the apache 2.0 license" in t,
    "BSD-2-Clause": lambda t: BSD in t and not ENDORSE.search(t),
    "BSD-3-Clause": lambda t: BSD in t and bool(ENDORSE.search(t)),
    "Zlib": lambda t: "altered source versions must be plainly marked as such" in t,
    "ISC": lambda t: USE in t and "provided that the above copyright notice" in t,
    "Unicode-3.0": lambda t: "unicode license v3" in t,
    "Unicode-DFS-2016": lambda t: UNICODE in t and "unicode license v3" not in t,
    "OFL-1.1": lambda t: "sil open font license version 1.1" in t,
    "0BSD": lambda t: USE in t and "provided that" not in t,
    "Unlicense": lambda t: "this is free and unencumbered software released into the public domain" in t,
    "CC0-1.0": lambda t: "cc0 1.0 universal" in t,
    "BSL-1.0": lambda t: "boost software license - version 1.0" in t,
    "MPL-2.0": lambda t: "mozilla public license version 2.0" in t or "mozilla public license, version 2.0" in t,
    "LGPL": lambda t: "gnu lesser general public license version" in t,
    "GPL": lambda t: "gnu general public license version" in t,
}


def identify(data):
    lines = (re.sub(r"^[\s/#*;>-]+", "", line) for line in data.decode("utf-8").splitlines())
    text = " ".join(" ".join(lines).split()).lower()
    return {name for name, mark in MARKS.items() if mark(text)}


def parse(expression):
    tokens = re.findall(r"[()]|[^\s()]+", expression.replace("/", " OR "))
    position = 0

    def take(expected=None):
        nonlocal position
        if position == len(tokens) or expected and tokens[position] != expected:
            raise ValueError(expression)
        position += 1
        return tokens[position - 1]

    def peek():
        return tokens[position] if position < len(tokens) else None

    def item():
        name = take()
        if name == "(":
            inner = group("OR")
            take(")")
            return inner
        if name in {")", "AND", "OR", "WITH"}:
            raise ValueError(expression)
        if peek() == "WITH":
            take()
            name += " WITH " + take()
        return name

    def group(word):
        parts = [group("AND") if word == "OR" else item()]
        while peek() == word:
            take()
            parts.append(group("AND") if word == "OR" else item())
        return parts[0] if len(parts) == 1 else (word, parts)

    tree = group("OR")
    if position != len(tokens):
        raise ValueError(expression)
    return tree


def render(tree, inside=False):
    if isinstance(tree, str):
        return tree
    text = f" {tree[0]} ".join(render(part, True) for part in tree[1])
    return f"({text})" if inside else text


def choose(tree, ranked):
    """Return the preferred licence set, or None when no alternative is allowed."""
    if isinstance(tree, str):
        return (tree,) if tree in ranked else None
    picks = [choose(part, ranked) for part in tree[1]]
    if tree[0] == "AND":
        return None if None in picks else tuple(dict.fromkeys(name for pick in picks for name in pick))
    options = [pick for pick in picks if pick]
    return min(options, key=lambda pick: max(map(ranked.index, pick)), default=None)


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


class Inventory:
    def __init__(self, root=ROOT):
        def table(name):
            return tomllib.loads((root / name).read_text("utf-8"))

        self.root = root
        self.policy = table("specs/licenses.toml")
        self.spelling = table("specs/spelling.toml")
        self.channel = table("rust-toolchain.toml")["toolchain"]["channel"]
        self.manifest = table("Cargo.toml")["workspace"]["package"]
        packages = table("Cargo.lock")["package"]
        self.locked = {f"{p['name']}-{p['version']}": p for p in packages if "source" in p}
        path = root / "specs/licenses.lock.json"
        self.records = json.loads(path.read_text("utf-8")) if path.is_file() else {}
        self.permitted = self.policy["permitted"]

    def rows(self, table, key):
        return {row["file"]: row for row in self.policy.get(table, []) if row["package"] == key}

    def conclude(self, declared, key, found):
        """Return (concluded expression, problem code) for the licence texts that were found."""
        tree = parse(declared)
        if choose(tree, self.permitted) is None:
            return None, "not_permitted"
        names = choose(tree, [name for name in self.permitted if name in found])
        if names is None:
            return None, "missing_text"
        extra = [row["license"] for row in self.rows("text", key).values()]
        return " AND ".join(dict.fromkeys([*names, *extra])), None

    def texts(self, key):
        folder = self.root / "licenses" / key
        return {p.relative_to(folder).as_posix(): p for p in sorted(folder.rglob("*")) if p.is_file()}


def audit(inventory):
    problems = []

    def report(code, subject, detail=None):
        problems.append({"problem": code, "subject": subject, "detail": detail})

    audit_packages(inventory, report)
    audit_toolchain(inventory, report)
    audit_spelling(inventory, report)
    audit_resources(inventory, report)
    if inventory.manifest["license"] != "MIT" or identify((inventory.root / "LICENSE").read_bytes()) != {"MIT"}:
        report("own_license", "LICENSE", inventory.manifest["license"])
    return problems


def audit_packages(inventory, report):
    known = set(inventory.locked) | {f"rust-std-{inventory.channel}"}
    known.add(PurePosixPath(inventory.spelling["source"]["license"]).parts[1])
    for folder in sorted(p.name for p in (inventory.root / "licenses").iterdir()):
        if folder not in known:
            report("stale_folder", folder)
    for key in sorted(set(inventory.records) - set(inventory.locked)):
        report("stale_record", key)
    for table in ("text", "unused", "upstream"):
        for row in inventory.policy.get(table, []):
            if row["package"] not in inventory.locked:
                report("stale_policy", row["package"], row["file"])
    for key, package in inventory.locked.items():
        if package["source"] != REGISTRY:
            report("source", key, package["source"])
            continue
        record = inventory.records.get(key)
        if record is None:
            report("unrecorded", key)
            continue
        if record["checksum"] != package["checksum"]:
            report("checksum", key, record["checksum"])
        disk = inventory.texts(key)
        for name in sorted(set(disk) | set(record["texts"])):
            if name not in disk:
                report("missing_file", key, name)
            elif name not in record["texts"]:
                report("unrecorded_file", key, name)
            elif digest(disk[name]) != record["texts"][name]:
                report("changed_file", key, name)
        for name, state in record["others"].items():
            if state == "unreviewed":
                report("unreviewed_file", key, name)
        found = set().union(*(identify(path.read_bytes()) for path in disk.values()))
        concluded, problem = inventory.conclude(record["declared"], key, found)
        if problem:
            report(problem, key, record["declared"])
        elif concluded != record["concluded"]:
            report("concluded", key, concluded)
        for name, row in inventory.rows("text", key).items():
            if row["license"] not in inventory.permitted:
                report("not_permitted", key, row["license"])
            if name in disk and row["license"] not in identify(disk[name].read_bytes()):
                report("text_mismatch", key, name)
        for name, row in inventory.rows("upstream", key).items():
            if name in disk and digest(disk[name]) != row["sha256"]:
                report("changed_file", key, name)


def audit_toolchain(inventory, report):
    policy = inventory.policy["toolchain"]
    key = f"rust-std-{inventory.channel}"
    path = inventory.root / "licenses" / key / "COPYRIGHT-library.html"
    if not path.is_file():
        report("missing_file", key, path.name)
        return
    if digest(path) != policy["sha256"]:
        report("changed_file", key, path.name)
    for name, declared in library_crates(path.read_text("utf-8")):
        if choose(parse(declared), inventory.permitted) is None and name not in policy["unlinked"]:
            report("not_permitted", key, f"{name}: {declared}")


def library_crates(page):
    pattern = r"<h3>\S+ ([^<]+)</h3>(?:(?!<h3>).)*?<b>License:</b>\s*([^<]+?)\s*</p>"
    crates = re.findall(pattern, page, re.S)
    if not crates or len(crates) != page.count("<h3>"):
        raise ValueError(("COPYRIGHT-library.html", len(crates), page.count("<h3>")))
    return crates


def notice_sections(text):
    """Split the ESDB notice at its `=== NAME` headings; the general part has an empty name."""
    parts = re.split(r"(?m)^===[ ]?(.*)\n", text)
    return {"": parts[0].strip(), **{name: body.strip() for name, body in zip(parts[3::2], parts[4::2])}}


def audit_spelling(inventory, report):
    source = inventory.spelling["source"]
    path = inventory.root / source["license"]
    if not path.is_file():
        report("missing_file", "spelling", source["license"])
        return
    if digest(path) != source["license_sha256"]:
        report("changed_file", "spelling", source["license"])
    sections = notice_sections(path.read_text("utf-8"))
    needed = {"", *(name for row in inventory.spelling["dictionary"] for name in row["extra"] if name.isupper())}
    for name in sorted(needed - set(sections)):
        report("missing_text", "spelling", name)
    folder = inventory.root / source["root"]
    rows = [inventory.spelling["common"], inventory.spelling["supplement"], *inventory.spelling["dictionary"]]
    listed = {row["file"]: row["sha256"] for row in rows}
    actual = {p.name for p in folder.iterdir()}
    for name in sorted(actual ^ set(listed)):
        report("unregistered_resource" if name in actual else "missing_file", "spelling", name)
    for name in sorted(actual & set(listed)):
        if digest(folder / name) != listed[name]:
            report("changed_file", "spelling", name)


def audit_resources(inventory, report):
    listed = {}
    tables = inventory.policy["data"]
    for row in tables:
        if row["license"] not in inventory.permitted:
            report("not_permitted", row["files"], row["license"])
        if not any(inventory.root.glob(row["files"])):
            report("stale_policy", row["files"])
    for row in inventory.policy["resource"]:
        listed[row["file"]] = row["sha256"]
        allowed = inventory.permitted if row["shipped"] else [*inventory.permitted, *inventory.policy["test_only"]]
        if row["license"] not in allowed:
            report("not_permitted", row["file"], row["license"])
        text = inventory.root / row["text"]
        if not text.is_file():
            report("missing_file", row["file"], row["text"])
        elif row["license"] not in identify(text.read_bytes()):
            report("text_mismatch", row["file"], row["text"])
        elif digest(text) != row["text_sha256"]:
            report("changed_file", row["file"], row["text"])
    for top in (".github", "acceptance", "bench", "crates", "docs", "scripts", "specs", "tests"):
        for folder, folders, files in os.walk(inventory.root / top):
            folders[:] = [name for name in folders if name not in {"__pycache__", "target"}
                          and Path(folder, name) != inventory.root / "bench/out"]
            for name in files:
                path = (Path(folder) / name).relative_to(inventory.root).as_posix()
                spelling = path.startswith(inventory.spelling["source"]["root"] + "/")
                if path not in listed and not spelling and (RESOURCE.search(name) or "/resources/" in path):
                    report("unregistered_resource", path)
                if DATA.search(name) and not any(PurePosixPath(path).match(row["files"]) for row in tables):
                    report("unregistered_data", path)
    for path, expected in listed.items():
        file = inventory.root / path
        if not file.is_file():
            report("missing_file", path)
        elif digest(file) != expected:
            report("changed_file", path)


def read_archive(inventory, key, cache):
    data = (cache / f"{key}.crate").read_bytes()
    if sha256(data).hexdigest() != inventory.locked[key]["checksum"]:
        raise ValueError((key, "checksum"))
    with tarfile.open(fileobj=BytesIO(data)) as archive:
        members = {m.name.removeprefix(key + "/"): m for m in archive if m.isfile()}
        manifest = tomllib.loads(archive.extractfile(members["Cargo.toml"]).read().decode("utf-8"))["package"]
        wanted = {*inventory.rows("text", key), *inventory.rows("unused", key)}
        for name in members:
            leaf = PurePosixPath(name)
            if CANDIDATE.search(leaf.name) and leaf.suffix not in {".rs", ".py", ".html", ".json"}:
                wanted.add(name)
        files = {name: archive.extractfile(members[name]).read() for name in sorted(wanted)}
    return manifest, files


def classify(inventory, key, manifest, files):
    """Return the lock record and the texts to keep for one published archive."""
    texts, unused = inventory.rows("text", key), inventory.rows("unused", key)
    kept = {}
    for name, row in inventory.rows("upstream", key).items():
        kept[name] = (inventory.root / "licenses" / key / name).read_bytes()
        if sha256(kept[name]).hexdigest() != row["sha256"]:
            raise ValueError((key, name))
    top = {name: data for name, data in files.items() if "/" not in name}
    found = {name: identify(data) for name, data in {**top, **kept}.items()}
    declared = manifest.get("license")
    if not declared:
        raise ValueError((key, "license", manifest.get("license-file")))
    concluded, _ = inventory.conclude(declared, key, set().union(*found.values()))
    names = set(concluded.split(" AND ")) if concluded else set()
    mentioned = set(re.split(r" (?:AND|OR) ", re.sub(r"[()]", "", render(parse(declared)))))
    others = {}
    for name in sorted(files, key=lambda name: (-len(name), name)):
        if name in unused:
            others[name] = "unused"
        elif name in texts:
            kept[name] = files[name]
        elif name not in top or not found[name] <= mentioned:
            kept[name] = files[name]
            others[name] = "unreviewed"
        elif found[name] and not found[name] & names:
            others[name] = "alternative"
        elif files[name] in kept.values():
            others[name] = "duplicate"
        else:
            kept[name] = files[name]
    record = {
        "checksum": inventory.locked[key]["checksum"],
        "declared": declared,
        "concluded": concluded,
        "texts": {name: sha256(kept[name]).hexdigest() for name in sorted(kept)},
        "others": dict(sorted(others.items())),
    }
    return record, kept


def update(inventory, cache, check):
    """Rebuild the lock record from the published archives. Return the paths that differ."""
    records, changed = {}, []
    for key in sorted(inventory.locked):
        record, kept = classify(inventory, key, *read_archive(inventory, key, cache))
        records[key] = record
        disk = inventory.texts(key)
        for name in sorted(set(disk) & set(record["others"]) | set(kept)):
            path = inventory.root / "licenses" / key / name
            if name in disk and name in kept and path.read_bytes() == kept[name]:
                continue
            changed.append(path.relative_to(inventory.root).as_posix())
            if check:
                continue
            if name in kept:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(kept[name])
            else:
                path.unlink()
    if records != inventory.records:
        changed.append("specs/licenses.lock.json")
        if not check:
            text = json.dumps(records, indent=1, ensure_ascii=False) + "\n"
            (inventory.root / "specs/licenses.lock.json").write_text(text, "utf-8", newline="\n")
            inventory.records = records
    return changed


def resolve(inventory, target):
    """Return the workspace members and each locked package's role on one target."""
    data = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--frozen", "--format-version", "1", "--filter-platform", target], cwd=inventory.root,
    ))
    packages = {p["id"]: p for p in data["packages"]}
    macros = {key for key, p in packages.items() if any("proc-macro" in t["kind"] for t in p["targets"])}
    edges = {}
    for node in data["resolve"]["nodes"]:
        edges[node["id"]] = [
            (dep["pkg"], "build" if kind["kind"] is None and dep["pkg"] in macros else kind["kind"] or "linked")
            for dep in node["deps"] for kind in dep["dep_kinds"]
        ]
    members = data["workspace_members"]
    roles = dict.fromkeys(members, "linked")
    for role, starts in (("linked", {"linked"}), ("build", {"linked", "build"}), ("dev", {"linked", "build", "dev"})):
        pending = [key for key, known in roles.items() if known in starts]
        while pending:
            parent = pending.pop()
            for child, kind in edges[parent]:
                if child in roles or kind == "dev" and parent not in members:
                    continue
                if role == "linked" and kind != "linked" or role == "build" and kind == "dev":
                    continue
                roles[child] = role
                pending.append(child)
    links = {(parent, child, kind) for parent in roles for child, kind in edges[parent] if child in roles
             if kind != "dev" or parent in members}
    return members, packages, roles, links


def created():
    stamp = os.environ.get("SOURCE_DATE_EPOCH")
    if stamp is None:
        stamp = subprocess.check_output(["git", "log", "-1", "--format=%ct"], cwd=ROOT, text=True)
    return datetime.fromtimestamp(int(stamp), timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def copyrights(texts):
    lines = [" ".join(line.split()) for text in texts for line in text.splitlines()]
    found = [line for line in lines if re.match(r"copyright\b.*(\d{4}|\(c\)|©)|©|\(c\) \d{4}", line, re.I)]
    return "\n".join(dict.fromkeys(found)) or "NOASSERTION"


def element(prefix, name):
    return f"SPDXRef-{prefix}-" + re.sub(r"[^A-Za-z0-9.-]", "-", name)


def package(identity, name, version, concluded, *, declared=None, location="NOASSERTION", copyright="NOASSERTION", **more):
    return {
        "SPDXID": identity, "name": name, "versionInfo": version, "downloadLocation": location,
        "filesAnalyzed": False, "licenseConcluded": concluded, "licenseDeclared": declared or concluded,
        "copyrightText": copyright, **more,
    }


def spdx(inventory, target, binaries, stamp):
    members, packages, roles, links = resolve(inventory, target)
    version = inventory.manifest["version"]
    identities, elements, files, relations = {}, [], [], []

    def relate(source, kind, other):
        relations.append({"spdxElementId": source, "relationshipType": kind, "relatedSpdxElement": other})

    root = element("Package", "ELY-Office-Core")
    own = copyrights([(inventory.root / "LICENSE").read_text("utf-8")])
    elements.append(package(root, "ELY-Office-Core", version, "MIT", location=REPOSITORY, copyright=own))
    relate("SPDXRef-DOCUMENT", "DESCRIBES", root)
    for key in sorted(roles, key=lambda key: (packages[key]["name"], packages[key]["version"])):
        info = packages[key]
        name = f"{info['name']}-{info['version']}"
        identities[key] = element("Package", name)
        if key in members:
            elements.append(package(identities[key], info["name"], info["version"], "MIT", copyright=own))
            relate(root, "CONTAINS", identities[key])
            continue
        record = inventory.records[name]
        texts = [path.read_text("utf-8") for path in inventory.texts(name).values()]
        elements.append(package(
            identities[key], info["name"], info["version"], record["concluded"],
            declared=render(parse(record["declared"])),
            location=f"https://crates.io/api/v1/crates/{info['name']}/{info['version']}/download",
            copyright=copyrights(texts),
            checksums=[{"algorithm": "SHA256", "checksumValue": record["checksum"]}],
            externalRefs=[{
                "referenceCategory": "PACKAGE-MANAGER", "referenceType": "purl",
                "referenceLocator": f"pkg:cargo/{info['name']}@{quote(info['version'])}",
            }],
        ))
    for parent, child, kind in sorted(links, key=lambda edge: (identities[edge[0]], identities[edge[1]], edge[2])):
        if kind == "linked":
            relate(identities[parent], "DEPENDS_ON", identities[child])
        else:
            relate(identities[child], f"{kind.upper()}_DEPENDENCY_OF", identities[parent])
    toolchain = inventory.policy["toolchain"]
    standard = element("Package", f"rust-std-{inventory.channel}")
    elements.append(package(
        standard, "rust-std", inventory.channel, toolchain["license"],
        location=f"https://static.rust-lang.org/dist/rust-std-{inventory.channel}-{target}.tar.xz",
        primaryPackagePurpose="LIBRARY",
    ))
    relate(root, "STATIC_LINK", standard)
    licences = spelling_elements(inventory, elements, files, relate, element("Package", f"eoc-doc-{version}"))
    system, runtimes = {}, {}
    for binary in binaries:
        data = binary.read_bytes()
        identity = element("File", binary.name)
        files.append(file_entry(identity, f"./{binary.name}", data, "NOASSERTION", ["BINARY"]))
        relate("SPDXRef-DOCUMENT", "DESCRIBES", identity)
        relate(identity, "GENERATED_FROM", root)
        relate(identity, "STATIC_LINK", standard)
        # A static library has no imports. The program that links it does.
        static = data.startswith(b"!<arch>\n")
        libraries = [] if static else sorted(set(check_imports(binary)))
        runtime = inventory.policy["c_runtime"]
        if not static and target in runtime["targets"] and not any(re.match(runtime["dynamic"], name, re.I) for name in libraries):
            # A program without the runtime DLL contains the runtime.
            relate(identity, "STATIC_LINK", element("Package", runtime["name"]))
            runtimes[runtime["name"]] = runtime["provider"]
        for library in libraries:
            provider = system_provider(inventory, target, library)
            system[library] = provider
            relate(identity, "DYNAMIC_LINK", element("Package", f"system-{library}"))
    for name, provider in runtimes.items():
        elements.append(package(
            element("Package", name), name, "NOASSERTION", "NOASSERTION", supplier=f"Organization: {provider}",
        ))
    for library, provider in system.items():
        elements.append(package(
            element("Package", f"system-{library}"), library, "NOASSERTION", "NOASSERTION",
            supplier=f"Organization: {provider}",
        ))
    document = {
        "spdxVersion": "SPDX-2.3", "dataLicense": "CC0-1.0", "SPDXID": "SPDXRef-DOCUMENT",
        "name": f"ELY-Office-Core-{version}-{target}",
        "creationInfo": {"created": stamp, "creators": ["Tool: scripts/licenses.py"]},
        "packages": elements, "files": files, "hasExtractedLicensingInfos": licences, "relationships": relations,
    }
    body = json.dumps(document, sort_keys=True, ensure_ascii=False)
    document["documentNamespace"] = f"https://spdx.org/spdxdocs/{document['name']}-{uuid5(NAMESPACE_URL, body)}"
    return document, sorted(
        f"{packages[key]['name']}-{packages[key]['version']}" for key, role in roles.items()
        if role != "dev" and key not in members
    )


def file_entry(identity, name, data, concluded, kinds):
    return {
        "SPDXID": identity, "fileName": name, "fileTypes": kinds, "licenseConcluded": concluded,
        "licenseInfoInFiles": ["NOASSERTION"], "copyrightText": "NOASSERTION",
        "checksums": [{"algorithm": "SHA1", "checksumValue": sha1(data).hexdigest()},
                      {"algorithm": "SHA256", "checksumValue": sha256(data).hexdigest()}],
    }


def spelling_elements(inventory, elements, files, relate, owner):
    source = inventory.spelling["source"]
    sections = notice_sections((inventory.root / source["license"]).read_text("utf-8"))
    database = element("Package", "ESDB")
    elements.append(package(
        database, "English Speller Database", source["version"], "LicenseRef-ESDB AND LicenseRef-ESDB-AU",
        location=source["archive"], copyright=copyrights(sections[name] for name in ("", "AU")),
        checksums=[{"algorithm": "SHA256", "checksumValue": source["sha256"]}],
    ))
    supplement = inventory.spelling["supplement"]
    rows = [{**inventory.spelling["common"], "extra": []}, {**supplement, "extra": []},
            *inventory.spelling["dictionary"]]
    for row in rows:
        own = row["file"] == supplement["file"]
        names = ["MIT"] if own else ["LicenseRef-ESDB"]
        if "AU" in row["extra"]:
            names.append("LicenseRef-ESDB-AU")
        if supplement["file"] in row["extra"]:
            names.append("MIT")
        path = f"{source['root']}/{row['file']}"
        identity = element("File", row["file"])
        files.append(file_entry(
            identity, "./" + path, (inventory.root / path).read_bytes(), " AND ".join(names), ["TEXT"],
        ))
        if not own:
            relate(identity, "DATA_FILE_OF", owner)
            relate(identity, "GENERATED_FROM", database)
        if supplement["file"] in row["extra"]:
            relate(identity, "GENERATED_FROM", element("File", supplement["file"]))
    return [{"licenseId": identity, "name": name, "extractedText": sections[section]} for identity, name, section in (
        ("LicenseRef-ESDB", "ESDB", ""), ("LicenseRef-ESDB-AU", "ESDB AU", "AU"),
    )]


def system_provider(inventory, target, library):
    for row in inventory.policy["system"]:
        if target in row["targets"] and re.fullmatch(row["library"], library, re.I):
            return row["provider"]
    raise ValueError(("unregistered_system_library", target, library))


class PlainText(HTMLParser):
    def __init__(self):
        super().__init__()
        self.parts, self.skip = [], 0

    def handle_starttag(self, tag, _):
        self.skip += tag in {"style", "script", "title"}

    def handle_endtag(self, tag):
        self.skip -= tag in {"style", "script", "title"}

    def handle_data(self, data):
        if not self.skip:
            self.parts.append(data)


def plain_text(page):
    parser = PlainText()
    parser.feed(page)
    parser.close()
    return re.sub(r"\n(?:[ \t]*\n){2,}", "\n\n", "".join(parser.parts)).strip("\n")


def notices(inventory, keys):
    def section(name, licence, location, texts):
        return "\n".join(["=" * 80, name, licence, location, "=" * 80, "", *(text.strip("\r\n") + "\n" for text in texts)])

    parts = []
    for key in keys:
        name, version = inventory.locked[key]["name"], inventory.locked[key]["version"]
        texts = [path.read_text("utf-8") for path in inventory.texts(key).values()]
        location = f"https://crates.io/crates/{name}/{version}"
        parts.append(section(f"{name} {version}", inventory.records[key]["concluded"], location, texts))
    source = inventory.spelling["source"]
    parts.append(section(
        f"English Speller Database {source['version']}", "LicenseRef-ESDB AND LicenseRef-ESDB-AU", source["archive"],
        [(inventory.root / source["license"]).read_text("utf-8")],
    ))
    page = inventory.root / "licenses" / f"rust-std-{inventory.channel}" / "COPYRIGHT-library.html"
    parts.append(section(
        f"Rust {inventory.channel}", inventory.policy["toolchain"]["license"],
        f"https://github.com/rust-lang/rust/tree/{inventory.channel}/library", [plain_text(page.read_text("utf-8"))],
    ))
    return "\n".join(parts)


def write(inventory, output, targets, binaries):
    problems = audit(inventory)
    if problems:
        return problems
    output.mkdir(parents=True, exist_ok=True)
    stamp = created()
    for target in targets:
        document, keys = spdx(inventory, target, binaries, stamp)
        base = document["name"]
        results = {
            f"{base}.spdx.json": json.dumps(document, indent=1, ensure_ascii=False) + "\n",
            f"{base}-third-party-notices.txt": notices(inventory, keys),
        }
        for name, text in results.items():
            data = text.encode("utf-8")
            (output / name).write_bytes(data)
            print(json.dumps({"file": name, "bytes": len(data), "sha256": sha256(data).hexdigest()}), flush=True)
    return []


def main(arguments):
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("check")
    refresh = commands.add_parser("update")
    refresh.add_argument("--check", action="store_true")
    make = commands.add_parser("write")
    make.add_argument("output", type=Path)
    make.add_argument("--target", action="append")
    make.add_argument("--binary", action="append", type=Path, default=[])
    options = parser.parse_args(arguments)
    inventory = Inventory()
    if options.command == "write":
        targets = options.target or inventory.policy["targets"]
        if unknown := set(targets) - set(inventory.policy["targets"]):
            parser.error(str(sorted(unknown)))
        if options.binary and len(targets) != 1:
            parser.error("--binary --target")
        problems = write(inventory, options.output, targets, [path.resolve(strict=True) for path in options.binary])
    else:
        problems = []
        if options.command == "update":
            home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
            cache, = (home / "registry/cache").glob("index.crates.io-*")
            changed = update(inventory, cache, options.check)
            for path in changed:
                print(json.dumps({"changed": path}))
            if options.check:
                problems = [{"problem": "outdated", "subject": path, "detail": None} for path in changed]
        problems += audit(inventory)
    for problem in problems:
        print(json.dumps(problem, ensure_ascii=False), file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
