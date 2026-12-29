import re
from collections import Counter

from . import BASE, MAP, OBSERVED
from .source import git, git_lines


PATCHES = "patches/libreoffice/"
PATCH_COLUMNS = ["id", "file", "mode", "blob", "introduced", "kind", "requirements", "core", "document"]
IMPACT = {
    "174371774": "DOC-02|DOC-05|DOC-06|DOC-09|DOC-12",
    "7a999a979": "DOC-02|DOC-05|DOC-06|LOK-05",
    "4b8b72b3e": "DOC-05|DOC-09",
    "5fd5ee3b2": "DOC-05|DOC-09",
    "9395e24f5": "DOC-09|DOC-11|DOC-16",
    "581365f50": "DOC-09|DOC-11|DOC-16",
    "401dc5529": "DOC-12",
    "a5d0c2d20": "DOC-12|TABLE-08|SHOW-03",
    "610c617ac": "DOC-02|DOC-12",
    "5a975a132": "DOC-02|LOK-05",
    "67d7960cf": "DOC-03|DOC-09|DOC-16",
    "9b527baf8": "DOC-03|DOC-09|DOC-16|LOK-02",
    "04decd649": "",
    "ae4a91c22": "DOC-02|DOC-07|DOC-08|DOC-11|DOC-12|DOC-16|LOK-05",
    "1ad31897e": "DOC-02|DOC-12|DOC-16|SHOW-03|LOK-05",
    "291ebe1b8": "DOC-02|SHOW-03|TABLE-07|LOK-05",
    "467ebfa7b": "DOC-02|SHOW-03|TABLE-07|LOK-05",
    "6d106578f": "DOC-02|TABLE-07|LOK-05",
}


def patches(host, revision):
    history = git(host, "log", "--first-parent", "--diff-merges=first-parent", "--no-renames",
                  "--diff-filter=A", "--format=%H", "--name-only", revision, "--", PATCHES)
    introduced = {}
    for line in git_lines(history):
        if re.fullmatch("[0-9a-f]{40}", line):
            commit = line
        elif line.startswith(PATCHES):
            introduced.setdefault(line, commit)
        elif line:
            raise ValueError(line)
    entries = {}
    for line in git_lines(git(host, "ls-tree", "-r", revision, "--", PATCHES)):
        meta, path = line.split("\t")
        mode, kind, blob = meta.split()
        file = path.removeprefix(PATCHES)
        key = file[:4]
        if mode not in {"100644", "100755"} or kind != "blob":
            raise ValueError(line)
        if not re.fullmatch(r"\d{4}-[\w-]+\.patch", file) or key in entries:
            raise ValueError(line)
        entries[key] = [key, file, mode, blob, introduced[path]]
    return entries


def revisions(host):
    span = BASE + ".." + OBSERVED
    main = set(git_lines(git(host, "rev-list", "--first-parent", span)))
    rows = [["commit", "parents", "lane", "requirements", "map", "test_paths", "patches", "other_paths"]]
    for entry in git_lines(git(host, "rev-list", "--parents", "--reverse", "--topo-order", span)):
        commit, *parents = entry.split()
        changes = git(host, "diff", "--no-ext-diff", "--no-textconv", "--no-renames", "--name-status",
                      parents[0], commit, "--")
        tests, patches, other = [], [], []
        for change in git_lines(changes):
            status, path = change.split("\t")
            if path.startswith(PATCHES):
                patches.append(status + ":" + path[len(PATCHES):][:4])
            elif re.search(r"(^|/|_)tests(/|\.rs$)", path) or path == "apps/ely-doc/src/props/chinese.rs":
                tests.append(status + ":" + path)
            else:
                other.append(status + ":" + path)
        mapping = git(host, "ls-tree", commit, "--", MAP)
        lane = "side" if commit not in main else "merge" if len(parents) > 1 else "main"
        rows.append([commit, "|".join(parents), lane, IMPACT[commit[:9]], mapping.split()[2] if mapping else "",
                     "|".join(tests), "|".join(patches), "|".join(other)])
    return rows


def changed(before, after, name):
    def comparable(row):
        if name == "commands.csv":
            return row[:-1]
        if name == "names.csv":
            sites = [Counter(s.rsplit(":", 1)[0] for s in cell.split("|")) for cell in row[2:-1]]
            return row[:2], sites, row[-1]
        raise ValueError(name)

    if before[0] != after[0]:
        raise ValueError((before[0], after[0]))
    rows = [["change", *after[0]]]
    old = {row[0]: row for row in before[1:]}
    for row in after[1:]:
        prior = old.pop(row[0], None)
        if not prior:
            rows.append(["A", *row])
        elif comparable(prior) != comparable(row):
            rows.append(["M", *row])
    rows.extend(["D", *row] for row in old.values())
    return rows
