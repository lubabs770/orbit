"""A tiny language server for Orbit's tests. Speaks just enough LSP:
diagnostics for the word `bad`, hover, completion, definition, references,
rename, code actions, formatting (trailing spaces), symbols, signature help.
Positions are UTF-16 (the default)."""
import json
import re
import sys

docs = {}


def send(msg):
    body = json.dumps(msg).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


def read():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        k, _, v = line.partition(b":")
        if k.lower() == b"content-length":
            length = int(v)
    return json.loads(sys.stdin.buffer.read(length))


def word_at(text, pos):
    line = text.split("\n")[pos["line"]]
    c = pos["character"]
    s = c
    while s > 0 and (line[s - 1].isalnum() or line[s - 1] == "_"):
        s -= 1
    e = c
    while e < len(line) and (line[e].isalnum() or line[e] == "_"):
        e += 1
    return line[s:e]


def occurrences(text, word):
    out = []
    for i, line in enumerate(text.split("\n")):
        for m in re.finditer(r"\b%s\b" % re.escape(word), line):
            out.append({"start": {"line": i, "character": m.start()},
                        "end": {"line": i, "character": m.end()}})
    return out


def publish(uri):
    send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
        "uri": uri,
        "diagnostics": [{"range": r, "severity": 1, "message": "bad word", "source": "fake"}
                        for r in occurrences(docs[uri], "bad")]}})


while True:
    m = read()
    if m is None:
        break
    method, mid, p = m.get("method"), m.get("id"), m.get("params") or {}
    result = None
    if method == "initialize":
        result = {"capabilities": {
            "textDocumentSync": 1, "hoverProvider": True, "definitionProvider": True,
            "referencesProvider": True, "renameProvider": True, "codeActionProvider": True,
            "documentFormattingProvider": True, "documentSymbolProvider": True,
            "completionProvider": {"triggerCharacters": ["."]},
            "signatureHelpProvider": {"triggerCharacters": ["("]}}}
    elif method == "textDocument/didOpen":
        docs[p["textDocument"]["uri"]] = p["textDocument"]["text"]
        publish(p["textDocument"]["uri"])
        continue
    elif method == "textDocument/didChange":
        docs[p["textDocument"]["uri"]] = p["contentChanges"][-1]["text"]
        publish(p["textDocument"]["uri"])
        continue
    elif method == "exit":
        break
    elif mid is None:
        continue
    elif method == "shutdown":
        result = None
    else:
        uri = p.get("textDocument", {}).get("uri")
        text = docs.get(uri, "")
        if method == "textDocument/hover":
            result = {"contents": {"kind": "markdown",
                                   "value": "```\ndocs for %s\n```" % word_at(text, p["position"])}}
        elif method == "textDocument/completion":
            # like real servers: a textEdit over the typed word
            pos = p["position"]
            line = text.split("\n")[pos["line"]]
            start = pos["character"]
            while start > 0 and (line[start - 1].isalnum() or line[start - 1] == "_"):
                start -= 1
            rng = {"start": {"line": pos["line"], "character": start}, "end": pos}
            result = {"isIncomplete": False, "items": [
                {"label": l, "textEdit": {"range": rng, "newText": l}, **extra}
                for l, extra in [("alpha", {"detail": "first"}), ("alphabet", {}), ("beta", {})]]}
        elif method == "textDocument/definition":
            occ = occurrences(text, word_at(text, p["position"]))
            result = {"uri": uri, "range": occ[0]} if occ else None
        elif method == "textDocument/references":
            result = [{"uri": uri, "range": r} for r in occurrences(text, word_at(text, p["position"]))]
        elif method == "textDocument/rename":
            word = word_at(text, p["position"])
            result = {"changes": {uri: [{"range": r, "newText": p["newName"]}
                                        for r in occurrences(text, word)]}}
        elif method == "textDocument/codeAction":
            result = [{"title": "replace bad with good", "kind": "quickfix",
                       "edit": {"changes": {uri: [{"range": r, "newText": "good"}
                                                  for r in occurrences(text, "bad")]}}}]
        elif method == "textDocument/formatting":
            lines = text.split("\n")
            result = [{"range": {"start": {"line": i, "character": len(l.rstrip())},
                                 "end": {"line": i, "character": len(l)}}, "newText": ""}
                      for i, l in enumerate(lines) if l != l.rstrip()]
        elif method == "textDocument/documentSymbol":
            result = [{"name": "main", "kind": 12,
                       "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
                       "selectionRange": {"start": {"line": 0, "character": 0},
                                          "end": {"line": 0, "character": 1}},
                       "children": [{"name": "inner", "kind": 13,
                                     "range": {"start": {"line": 1, "character": 0},
                                               "end": {"line": 1, "character": 1}},
                                     "selectionRange": {"start": {"line": 1, "character": 0},
                                                        "end": {"line": 1, "character": 1}}}]}]
        elif method == "textDocument/signatureHelp":
            result = {"signatures": [{"label": "call(a, b)"}], "activeSignature": 0}
    send({"jsonrpc": "2.0", "id": mid, "result": result})
