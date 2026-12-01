#!/usr/bin/env python3
"""A small language server for indiEdit's tests.

It logs every message it receives to log.jsonl beside itself, so a test can
check what the editor sent, and it answers with predictable results:

* problems: each "bad" in a document is an error and each "meh" a warning,
  with positions in UTF-16 code units, as the protocol has by default;
* completion: "alpha" (a function, as a snippet), "beta" (a variable), and
  "gamma" (replacing the word typed, and adding an include at the top);
* hover: the word under the cursor, in Markdown;
* definition: the line "def WORD" in the same document, or in a file named
  in a "see FILE" line;
* references and rename: every whole-word occurrence in the documents it has
  open, plus in "other.c" beside them on disk;
* formatting: removes trailing spaces;
* code actions: for a "bad" problem, a preferred quick fix replacing it with
  "good"; "Uppercase word", whose edit must be asked for (resolved); "Delete
  line", a command the server carries out by sending the editor an edit; and
  "Extract function", which is disabled;
* document outline: each "def NAME" line a function, holding the "field
  NAME" lines below it;
* project symbols: each "def NAME" line in the open documents and in the
  .c files of the project; those in files not open come without their
  place, which must be asked for (resolved);
* signature help: inside "name(...", the signature "name(int first, int
  second)", or for "emoji(", one whose label has a character UTF-16 counts
  as two, with parameters given as offsets.

Notifications under "fake/" let a test make it misbehave or report progress.
"""

import json
import os
import re
import sys
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = [None]
LOG = open(os.path.join(HERE, "log.jsonl"), "a", buffering=1)
docs = {}


def send(message):
    message["jsonrpc"] = "2.0"
    body = json.dumps(message).encode("utf-8")
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


def receive():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        name, _, value = line.partition(b":")
        if name.lower() == b"content-length":
            length = int(value)
    return json.loads(sys.stdin.buffer.read(length))


def utf16(text):
    return len(text.encode("utf-16-le")) // 2


def from_utf16(line, units):
    """The character index `units` UTF-16 code units into `line`."""
    count = 0
    for i, ch in enumerate(line):
        if count >= units:
            return i
        count += 2 if ord(ch) > 0xFFFF else 1
    return len(line)


def path_of(uri):
    return urllib.parse.unquote(urllib.parse.urlparse(uri).path)


def uri_of(path):
    return "file://" + urllib.parse.quote(path)


def text_of(uri):
    if uri in docs:
        return docs[uri]
    try:
        with open(path_of(uri), encoding="utf-8") as f:
            return f.read()
    except OSError:
        return ""


def span(line_no, line, start, end):
    return {
        "start": {"line": line_no, "character": utf16(line[:start])},
        "end": {"line": line_no, "character": utf16(line[:end])},
    }


def word_at(uri, position):
    lines = text_of(uri).split("\n")
    if position["line"] >= len(lines):
        return None
    line = lines[position["line"]]
    at = from_utf16(line, position["character"])
    for m in re.finditer(r"\w+", line):
        if m.start() <= at <= m.end():
            return m.group()
    return None


def occurrences(uri, word):
    found = []
    for n, line in enumerate(text_of(uri).split("\n")):
        for m in re.finditer(r"\b%s\b" % re.escape(word), line):
            found.append(span(n, line, m.start(), m.end()))
    return found


def searched(uri):
    """The documents a search from `uri` covers: those open, and other.c."""
    uris = list(docs)
    other = uri_of(os.path.join(os.path.dirname(path_of(uri)), "other.c"))
    if other not in uris and os.path.exists(path_of(other)):
        uris.append(other)
    return uris


def publish(uri, version=None):
    problems = []
    for n, line in enumerate(text_of(uri).split("\n")):
        for word, severity in (("bad", 1), ("meh", 2)):
            for m in re.finditer(word, line):
                problems.append({
                    "range": span(n, line, m.start(), m.end()),
                    "severity": severity,
                    "source": "fake",
                    "message": "%s is %s" % (word, "an error" if severity == 1 else "a warning"),
                })
    params = {"uri": uri, "diagnostics": problems}
    if version is not None:
        params["version"] = version
    send({"method": "textDocument/publishDiagnostics", "params": params})


def answer(method, params):
    if method == "initialize":
        ROOT[0] = path_of(params["rootUri"]) if params.get("rootUri") else None
        return {
            "capabilities": {
                "positionEncoding": "utf-16",
                "textDocumentSync": {"openClose": True, "change": 1, "save": {}},
                "completionProvider": {"triggerCharacters": ["."], "resolveProvider": False},
                "hoverProvider": True,
                "definitionProvider": True,
                "referencesProvider": True,
                "renameProvider": True,
                "documentFormattingProvider": True,
                "codeActionProvider": {"resolveProvider": True},
                "executeCommandProvider": {"commands": ["fake.deleteLine", "fake.show"]},
                "signatureHelpProvider": {"triggerCharacters": ["(", ","], "retriggerCharacters": [")"]},
                "workspaceSymbolProvider": {"resolveProvider": True},
                "documentSymbolProvider": True,
            },
            "serverInfo": {"name": "fake"},
        }
    if method == "shutdown":
        return None
    if method == "textDocument/completion":
        position = params["position"]
        line = text_of(params["textDocument"]["uri"]).split("\n")[position["line"]]
        at = start = from_utf16(line, position["character"])
        while start > 0 and (line[start - 1].isalnum() or line[start - 1] == "_"):
            start -= 1
        top = {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}
        return {"isIncomplete": False, "items": [
            {"label": "alpha", "kind": 3, "detail": "alpha(x)", "insertTextFormat": 2,
             "insertText": "alpha(${1:x})$0", "documentation": {"kind": "markdown", "value": "Does **alpha**."}},
            {"label": "beta", "kind": 6, "detail": "int"},
            # Replaces the word typed so far, and adds an include at the top.
            {"label": "gamma", "kind": 22, "sortText": "0",
             "textEdit": {"range": span(position["line"], line, start, at), "newText": "gamma_full"},
             "additionalTextEdits": [{"range": top, "newText": "#include <gamma.h>\n"}]},
        ]}
    if method == "textDocument/hover":
        word = word_at(params["textDocument"]["uri"], params["position"])
        if not word:
            return None
        return {"contents": {"kind": "markdown", "value": "**%s** is a word" % word}}
    if method == "textDocument/definition":
        uri = params["textDocument"]["uri"]
        word = word_at(uri, params["position"])
        if not word:
            return None
        places = [uri]
        for line in text_of(uri).split("\n"):
            if line.startswith("see "):
                places.append(uri_of(os.path.join(os.path.dirname(path_of(uri)), line[4:].strip())))
        for place in places:
            for n, line in enumerate(text_of(place).split("\n")):
                if line.startswith("def " + word):
                    return [{"uri": place, "range": span(n, line, 4, 4 + len(word))}]
        return []
    if method == "textDocument/references":
        uri = params["textDocument"]["uri"]
        word = word_at(uri, params["position"])
        return [{"uri": u, "range": r} for u in searched(uri) for r in occurrences(u, word)] if word else []
    if method == "textDocument/rename":
        uri = params["textDocument"]["uri"]
        word = word_at(uri, params["position"])
        if not word:
            raise ValueError("There is nothing to rename here")
        changes = {}
        for u in searched(uri):
            edits = [{"range": r, "newText": params["newName"]} for r in occurrences(u, word)]
            if edits:
                changes[u] = edits
        return {"changes": changes}
    if method == "textDocument/formatting":
        edits = []
        for n, line in enumerate(text_of(params["textDocument"]["uri"]).split("\n")):
            stripped = line.rstrip(" ")
            if stripped != line:
                edits.append({"range": span(n, line, len(stripped), len(line)), "newText": ""})
        return edits
    if method == "textDocument/codeAction":
        uri = params["textDocument"]["uri"]
        start = params["range"]["start"]
        actions = []
        for problem in params["context"]["diagnostics"]:
            if problem["message"] == "bad is an error":
                actions.append({"title": "Replace bad with good", "kind": "quickfix", "isPreferred": True,
                                "diagnostics": [problem],
                                "edit": {"changes": {uri: [{"range": problem["range"], "newText": "good"}]}}})
        actions.append({"title": "Uppercase word", "kind": "refactor.rewrite",
                        "data": {"uri": uri, "position": start}})
        actions.append({"title": "Delete line", "kind": "source",
                        "command": {"title": "Delete line", "command": "fake.deleteLine",
                                    "arguments": [uri, start["line"]]}})
        actions.append({"title": "Extract function", "kind": "refactor.extract",
                        "disabled": {"reason": "Select an expression first"}})
        return actions
    if method == "codeAction/resolve":
        if "data" not in params:
            return params
        data = params["data"]
        lines = text_of(data["uri"]).split("\n")
        line = lines[data["position"]["line"]]
        at = from_utf16(line, data["position"]["character"])
        for m in re.finditer(r"\w+", line):
            if m.start() <= at <= m.end():
                edit = {"range": span(data["position"]["line"], line, m.start(), m.end()), "newText": m.group().upper()}
                params["edit"] = {"documentChanges": [{"textDocument": {"uri": data["uri"], "version": None}, "edits": [edit]}]}
        return params
    if method == "workspace/executeCommand" and params["command"] == "fake.show":
        uri, line = params["arguments"]
        send({"id": "show-1", "method": "window/showDocument", "params": {
            "uri": uri, "takeFocus": True,
            "selection": {"start": {"line": line, "character": 2}, "end": {"line": line, "character": 2}}}})
        return None
    if method == "workspace/executeCommand":
        uri, line = params["arguments"]
        # Carried out by asking the editor to make the edit.
        send({"id": "apply-1", "method": "workspace/applyEdit", "params": {"label": "Delete line", "edit": {
            "changes": {uri: [{"range": {"start": {"line": line, "character": 0},
                                         "end": {"line": line + 1, "character": 0}}, "newText": ""}]}}}})
        return None
    if method == "textDocument/signatureHelp":
        position = params["position"]
        line = text_of(params["textDocument"]["uri"]).split("\n")[position["line"]]
        before = line[:from_utf16(line, position["character"])]
        depth, active, i = 0, 0, len(before)
        while i > 0:
            i -= 1
            c = before[i]
            if c == ")":
                depth += 1
            elif c == "(":
                if depth == 0:
                    break
                depth -= 1
            elif c == "," and depth == 0:
                active += 1
        else:
            return None
        name = re.search(r"(\w+)$", before[:i])
        if not name:
            return None
        name = name.group(1)
        if name == "emoji":
            label = "emoji(\U0001F600 face, int n)"
            params_ = [{"label": [utf16("emoji("), utf16("emoji(\U0001F600 face")]},
                       {"label": [utf16("emoji(\U0001F600 face, "), utf16("emoji(\U0001F600 face, int n")]}]
        else:
            label = "%s(int first, int second)" % name
            params_ = [{"label": "int first", "documentation": "the first"}, {"label": "int second"}]
        return {"signatures": [{"label": label, "documentation": "Calls **%s**." % name, "parameters": params_}],
                "activeSignature": 0, "activeParameter": active}
    if method == "textDocument/documentSymbol":
        symbols = []
        for n, line in enumerate(text_of(params["textDocument"]["uri"]).split("\n")):
            if line.startswith("def "):
                name = line[4:].strip()
                symbols.append({"name": name, "kind": 12, "detail": "def", "range": span(n, line, 0, len(line)),
                                "selectionRange": span(n, line, 4, 4 + len(name)), "children": []})
                continue
            m = re.search(r"field (\w+)", line)
            if m and symbols:
                symbols[-1]["children"].append({"name": m.group(1), "kind": 8, "range": span(n, line, 0, len(line)),
                                                "selectionRange": span(n, line, m.start(1), m.end(1))})
                symbols[-1]["range"]["end"] = {"line": n, "character": utf16(line)}
        return symbols
    if method == "workspace/symbol":
        query = params["query"].lower()
        def matches(name):
            rest = iter(name.lower())
            return all(c in rest for c in query)
        found = []
        uris = list(docs)
        for folder, _, names in os.walk(ROOT[0] or HERE):
            for name in sorted(names):
                uri = uri_of(os.path.join(folder, name))
                if name.endswith(".c") and uri not in uris:
                    uris.append(uri)
        for uri in uris:
            for n, line in enumerate(text_of(uri).split("\n")):
                if line.startswith("def ") and matches(line[4:].strip()):
                    name = line[4:].strip()
                    if uri in docs:
                        found.append({"name": name, "kind": 12, "containerName": os.path.basename(path_of(uri)),
                                      "location": {"uri": uri, "range": span(n, line, 4, 4 + len(name))}})
                    else:
                        found.append({"name": name, "kind": 23, "location": {"uri": uri}, "data": {"line": n}})
        return found
    if method == "workspaceSymbol/resolve":
        line_no = params["data"]["line"]
        line = text_of(params["location"]["uri"]).split("\n")[line_no]
        params["location"]["range"] = span(line_no, line, 4, len(line))
        return params
    if method == "fake/never":
        return Ellipsis
    raise NotImplementedError(method)


def main():
    asked = 0
    while True:
        message = receive()
        if message is None:
            return
        LOG.write(json.dumps(message) + "\n")
        method = message.get("method")
        params = message.get("params") or {}
        if method is None:
            continue  # an answer to one of our requests; the log has it
        if "id" in message:
            try:
                result = answer(method, params)
            except NotImplementedError:
                send({"id": message["id"], "error": {"code": -32601, "message": "unknown method " + method}})
                continue
            except ValueError as e:
                send({"id": message["id"], "error": {"code": -32803, "message": str(e)}})
                continue
            if result is not Ellipsis:
                send({"id": message["id"], "result": result})
            continue
        if method == "initialized":
            # Ask the editor something, as servers do, to see it answer.
            asked += 1
            send({"id": "ask-%d" % asked, "method": "workspace/configuration",
                  "params": {"items": [{"section": "fake"}, {"section": "other"}]}})
        elif method == "textDocument/didOpen":
            doc = params["textDocument"]
            docs[doc["uri"]] = doc["text"]
            publish(doc["uri"], doc["version"])
        elif method == "textDocument/didChange":
            doc = params["textDocument"]
            docs[doc["uri"]] = params["contentChanges"][-1]["text"]
            publish(doc["uri"], doc["version"])
        elif method == "textDocument/didClose":
            docs.pop(params["textDocument"]["uri"], None)
        elif method == "exit":
            return
        elif method == "fake/progress":
            send({"method": "$/progress", "params": params})
        elif method == "fake/publish":
            publish(params["uri"])
        elif method == "fake/crash":
            sys.exit(3)


if __name__ == "__main__":
    main()
