import re
from collections import Counter, defaultdict


_ROOT = "crates/ely-lok/src/"
_DOC = "client/doc"
_CLIENTS = ("client", _DOC, "client/idle", "client/load", "client/run", "handshake")
_LOOPS = ("worker", "worker/messages", "worker/unipoll")
_DEV = {"RUN_MACRO", "DELETE_READ", "TIMED_WAITS"}
_SPECIAL = {
    "EVENTS": ("notification", "worker_to_client"),
    "WAIT": ("notification", "client_to_worker"),
    "OK": ("response", "worker_to_client"),
    "ERR": ("response", "worker_to_client"),
}
_NORMAL = ("request", "client_to_worker")
_WIRE = "wire number tag kind direction dev_only condition wire_at defined_at sent_at received_at condition_at".split()
_METHODS = "method kind tags helpers defined_at route_at condition condition_at".split()
_REQUEST = re.compile(r"\b(?:self|worker)\.request\(\s*tag::([A-Z_]+)\b")


def _point(name, source, offset):
    return _ROOT + name + ".rs:" + str(source.count("\n", 0, offset) + 1)


def _refs(src, name, pattern, count=1):
    matches = list(re.finditer(pattern, src[name], re.M))
    if len(matches) != count:
        raise ValueError((name, pattern, count, len(matches)))
    return "|".join(_point(name, src[name], match.start()) for match in matches)


def _conditions(src):
    dev = [
        _refs(src, "client/command", r'command\.arg\("--dev"\)'),
        _refs(src, "worker", r'args\(\)\.any\(.+== "--dev"'),
    ]
    gate = r"dev_mode\(\) && cfg!\(debug_assertions\)"
    conditions = {
        "SAVE_AS": ("snapshot_probe:dev+debug_assertions", [
            _refs(src, "worker/save", r"let probed = probed\("),
            _refs(src, "worker/save", r'\| "Snapshot" \|'),
            _refs(src, "worker/save", r'strip_prefix\("Snapshot:"\)'),
            _refs(src, "worker/save", r"if !\(" + gate + r"\) \{\s*return Err\("),
            *dev,
        ]),
        "EXPECT": ("addressed+revision", [
            _refs(src, "client/run", r"if addressed \{"),
            _refs(src, "worker/revision", r"if now != expected"),
        ]),
        "SHOWN": ("shown_page+optional_effect_order", [
            _refs(src, "client/run", r"if on_page \{"),
            _refs(src, "client/run", r"if at > 0 && .*\.on_shown_page\("),
            _refs(src, "worker/revision", r"if shown != asked"),
            _refs(src, "worker/revision", r"!same_order\("),
        ]),
        "REVISION": ("client:cfg_view", [
            _refs(src, "client/run", r'#\[cfg\(feature = "view"\)\]\s*pub\(crate\) fn state\b'),
        ]),
        "SLIDE_LAYER": ("painted+chunked", [
            _refs(src, _DOC, r"if painted != 0"),
            _refs(src, _DOC, r"if pixels\.len\(\) as u64 >= total"),
        ]),
        "HELLO": ("package_version+wire+kernel_id", [
            _refs(src, "endpoint", r'CARGO_PKG_VERSION.*ipc::WIRE'),
            _refs(src, "endpoint", r"version, kernel_id\(install\)"),
            _refs(src, "endpoint", r"if theirs != \*ours"),
        ]),
        "RELEASE": ("ack_then_idle_handover+eof", [
            _refs(src, "worker", r"write_frame\(.+tag::OK, id,"),
            _refs(src, "worker", r"input\.hand_over\("),
            _refs(src, "endpoint", r"self\.idle\.take\(\)"),
            _refs(src, "endpoint", r"if let Some\(frame\) = ipc::read_frame"),
            _refs(src, "endpoint", r"^        greet\(&mut read, &mut write, &ours\)\?;"),
        ]),
        "WAIT": ("lock_wait_begin_end", [
            _refs(src, "client/wait", r"self\.note\((?:true|false)\)", 2),
            *(_refs(src, name, r"if waits::noted\(") for name in _LOOPS),
            _refs(src, "worker/waits", r"WAITS\.(?:fetch_add|try_update)\(", 2),
        ]),
        "EVENTS": ("document_callback", [
            _refs(src, "worker", r"events::watch\("),
            _refs(src, "events", r"set_callback\(Some\(on_event\)"),
            _refs(src, "events", r"record\(slot, kind,"),
            *(_refs(src, name, r"spawn\(events::push\)") for name in _LOOPS),
            _refs(src, "worker/events", r"events::unpushed\("),
            _refs(src, "client/frames", r"feed\.push\("),
        ]),
    }
    for tag in ("OK", "ERR"):
        conditions[tag] = ("request_id|hello_unasked", [
            _refs(src, "client", r"wait::send\(.+request, self\.asked,"),
            _refs(src, "client/wait", r"write_frame\(pipe, request, id,"),
            *(_refs(src, name, r"^ +answer\(lok.*?, tag, id,") for name in _LOOPS),
            _refs(src, "worker", r"write_frame\(.+reply(?:_tag|\.0), id,", 2),
            _refs(src, "client/frames", r"replies\.send\(Ok\(frame\)\)"),
            _refs(src, "client", r"ipc::check_reply\(self\.asked,", 2),
            _refs(src, "endpoint", r"tag::" + tag + r",\s*ipc::UNASKED"),
        ])
    for tag in sorted(_DEV):
        arm, = re.finditer(r"^        tag::" + tag + r" => .*?^        \}", src["worker"], re.M | re.S)
        guard, = re.finditer(r"(?:if |match )" + gate, arm[0])
        refusal, = re.finditer(r"(?:else \{|false =>)\s*(?=Err\()", arm[0])
        evidence = [
            *dev,
            _point("worker", src["worker"], arm.start() + guard.start()),
            _point("worker", src["worker"], arm.start() + refusal.end()),
        ]
        condition = "dev+debug_assertions"
        if tag == "TIMED_WAITS":
            evidence.append(_refs(src, "client/run", r"#\[cfg\(test\)\]\s*pub\(crate\) fn timed_waits\b"))
            condition = "client:cfg_test|" + condition
        conditions[tag] = (condition, evidence)
    return conditions


def _routes(src):
    sent = defaultdict(list)
    received = {}
    for name in _CLIENTS:
        for match in _REQUEST.finditer(src[name]):
            sent[match[1]].append(_point(name, src[name], match.start(1)))
    for match in re.finditer(r"^        tag::([A-Z_]+) =>", src["worker"], re.M):
        if match[1] in received:
            raise ValueError(match[1])
        received[match[1]] = _point("worker", src["worker"], match.start())
    sent["SHUTDOWN"].append(_refs(src, "client", r"wait::send\(.+tag::SHUTDOWN,"))
    received["SHUTDOWN"] = _refs(src, "worker", r"if tag == tag::SHUTDOWN")
    received["RELEASE"] = _refs(src, "worker", r"Some\(\(tag::RELEASE,")
    sent["HELLO"].append(_refs(src, "endpoint", r"write_frame\(.+tag::HELLO,"))
    received["HELLO"] = _refs(src, "endpoint", r"Some\(\(tag::HELLO,")
    sent["WAIT"].append(_refs(src, "client/wait", r"send\(.+tag::WAIT, 0,"))
    received["WAIT"] = _refs(src, "worker/waits", r"if asked != tag::WAIT")
    sent["EVENTS"].append(_refs(src, "worker/events", r"write_frame\(.+tag::EVENTS, ipc::UNASKED"))
    received["EVENTS"] = _refs(src, "client/frames", r"Some\(\(tag::EVENTS,.+unpack_pushed")
    for tag in ("OK", "ERR"):
        sent[tag] = [
            _refs(src, "worker", r"(?:\(|&mut \*out, |^ +)tag::" + tag + ",", 3),
            _refs(src, "endpoint", r"tag::" + tag + r",\s*ipc::UNASKED"),
        ]
        received[tag] = "|".join([
            _refs(src, "client", "tag::" + tag + r"(?: =>|, _,)", 2),
            _refs(src, "endpoint", r"Some\(\(tag::" + tag + ","),
        ])
    return sent, received


def _wire(src):
    ipc = src["ipc"]
    version, = re.findall(r"^pub const WIRE: u32 = (\d+);$", ipc, re.M)
    wire_at = _refs(src, "ipc", r"^pub const WIRE:")
    block, = re.finditer(r"^pub mod tag \{(.*?)^\}", ipc, re.M | re.S)
    constants = re.compile(r"^    pub const ([A-Z_]+): u8 = (\d+);$", re.M)
    tags = list(constants.finditer(ipc, block.start(1), block.end(1)))
    sent, received = _routes(src)
    conditions = _conditions(src)
    if set(sent) != set(received) or set(sent) != {m[1] for m in tags}:
        raise ValueError((set(sent) ^ set(received), set(sent) ^ {m[1] for m in tags}))
    rows = [_WIRE.copy()]
    for match in sorted(tags, key=lambda m: int(m[2])):
        tag, number = match.groups()
        kind, direction = _SPECIAL.get(tag, _NORMAL)
        condition, evidence = conditions.get(tag, ("", []))
        rows.append([
            version, number, tag, kind, direction,
            str(int(tag in _DEV)), condition, wire_at, _point("ipc", ipc, match.start()),
            "|".join(sent[tag]), received[tag], "|".join(evidence),
        ])
    return rows


def _methods(src):
    doc = src[_DOC]
    functions = {}
    for block in re.finditer(r"^impl Doc \{(.*?)^\}", doc, re.M | re.S):
        pattern = re.compile(r"^    (pub )?fn (\w+)\(.*?^    \}", re.M | re.S)
        for fn in pattern.finditer(doc, block.start(1), block.end(1)):
            if fn[2] in functions:
                raise ValueError(fn[2])
            functions[fn[2]] = fn
    owner = _refs(src, "client", r"match doc\.worker == self\.session")
    rows = [_METHODS.copy()]
    for name, method in functions.items():
        if not method[1]:
            continue
        tags, helpers, route, conditions, evidence = [], [], [], [], []
        test = re.search(r"^    #\[cfg\(test\)\]\n\Z", doc[:method.start()], re.M)
        if test:
            conditions.append("cfg_test")
            evidence.append(_point(_DOC, doc, test.start()))

        def trace(fn):
            calls = list(_REQUEST.finditer(doc, fn.start(), fn.end()))
            for call in calls:
                tags.append(call[1])
                route.append(_point(_DOC, doc, call.start(1)))
            if calls:
                check, = re.finditer(r"worker\.doc_id\(self\)", fn[0])
                evidence.append(_point(_DOC, doc, fn.start() + check.start()))
            for call in re.finditer(r"\bself\.(\w+)\(worker,", fn[0]):
                if call[1] in helpers or call[1] not in functions or functions[call[1]][1]:
                    raise ValueError((name, call[1]))
                helper = functions[call[1]]
                helpers.append(call[1])
                route.append(_point(_DOC, doc, fn.start() + call.start()))
                route.append(_point(_DOC, doc, helper.start()))
                trace(helper)

        trace(method)
        if tags:
            kind = "test" if test else "worker"
            conditions.append("same_worker")
            evidence.append(owner)
        else:
            kind = "local"
            field, = re.finditer(r"self\.(?:kind|rev) (?:==|>) ", method[0])
            route.append(_point(_DOC, doc, method.start() + field.start()))
        rows.append([
            name, kind, "|".join(tags), "|".join(helpers), _point(_DOC, doc, method.start()),
            "|".join(route), "|".join(conditions), "|".join(evidence),
        ])
    return rows


def _validate(wire, methods):
    if not wire or wire[0] != _WIRE or not methods or methods[0] != _METHODS:
        raise ValueError("schema")
    tags = set()
    requests = {}
    numbers = set()
    for row in wire[1:]:
        version, number, tag, kind, direction, dev, condition, at, definition, sent, received, proof = row
        if version != "18" or not tag or tag in tags or number in numbers:
            raise ValueError((version, tag, number))
        if not all((at, definition, sent, received)) or bool(condition) != bool(proof):
            raise ValueError((tag, "evidence"))
        if dev != str(int(tag in _DEV)) or (tag in _DEV and "dev+debug_assertions" not in condition):
            raise ValueError((tag, "dev"))
        if (kind, direction) != _SPECIAL.get(tag, _NORMAL):
            raise ValueError((tag, kind, direction))
        if kind == "request":
            for site in sent.split("|"):
                if site in requests:
                    raise ValueError((site, tag))
                requests[site] = tag
        numbers.add(number)
        tags.add(tag)
    if numbers != {str(n) for n in [*range(1, 9), *range(10, 47), 100, 101]}:
        raise ValueError("wire_ids")
    kinds = Counter()
    names = set()
    for row in methods[1:]:
        name, kind, calls, helpers, definition, route, condition, proof = row
        if not name or name in names or not definition or not route:
            raise ValueError((name, "method"))
        names.add(name)
        kinds[kind] += 1
        if (kind == "test") != ("cfg_test" in condition) or bool(proof) != bool(condition):
            raise ValueError((name, "condition"))
        if kind == "local":
            if calls or helpers or condition:
                raise ValueError((name, kind))
            continue
        linked = [requests[site] for site in route.split("|") if site in requests]
        if calls.split("|") != linked or "same_worker" not in condition:
            raise ValueError((name, calls, linked))
    if kinds != {"local": 3, "worker": 20, "test": 2}:
        raise ValueError(kinds)


def extract(read):
    files = (
        "ipc", *_CLIENTS, *_LOOPS, "client/command", "client/frames", "client/wait",
        "endpoint", "events", "worker/events", "worker/revision", "worker/save", "worker/waits",
    )
    src = {name: read(_ROOT + name + ".rs") for name in files}
    wire, methods = _wire(src), _methods(src)
    _validate(wire, methods)
    return {"wire.csv": wire, "methods.csv": methods}
