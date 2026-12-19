"""Review the crate's public declarations and inherent methods emitted by stable rustdoc."""

import argparse
import html
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def public_signatures(parts):
    """Keep distinct overloads and explicit compatibility traits across targets."""
    receiver = None
    for part in parts:
        text = html.unescape(re.sub(r"<[^>]*>", "", part))
        text = " ".join(text.split()).replace("]pub ", "] pub ")
        text = re.sub(r"(?<=\S)where ", " where ", text)
        if text.startswith(("impl ", "impl<")):
            receiver = text
            if " for " in text:
                receiver = None
                if not re.match(
                    r"impl(?:<.*?>)? (?:Serialize|Deserialize<'de>|Debug|Clone|Error|Display|Default|Eq|PartialEq|Send|Sync|Transport) for ",
                    text,
                ):
                    continue
            yield text
        elif text.startswith(("pub ", "#[non_exhaustive]")):
            yield f"{receiver} | {text}" if receiver else text


def declarations(folder):
    files = [folder / "index.html"]
    seen = set()
    signatures = set()
    while files:
        document = files.pop()
        if document in seen:
            continue
        seen.add(document)
        raw = document.read_text()
        if document.name == "index.html":
            for item in re.findall(
                r'href="((?:\w+/)?(?:index|(?:fn|struct|trait|type|enum)\.[\w]+)\.html)"',
                raw,
            ):
                child = document.parent / item
                if child.is_file():
                    files.append(child)
            continue
        name = document.relative_to(folder).as_posix().removesuffix(".html")
        parts = re.findall(
            r'<(?:pre|h3|h4) class="(?:rust item-decl|code-header)">(.*?)</(?:pre|h3|h4)>',
            raw,
            re.S,
        )
        for signature in public_signatures(parts):
            signatures.add(name + " | " + signature)
    if len(signatures) < 70:
        raise RuntimeError("rustdoc did not emit the complete public interface")
    return "\n".join(sorted(signatures)) + "\n"


def check_api(baseline, compiled):
    if baseline != compiled:
        raise RuntimeError("The reviewed and compiled public interfaces differ")


def verify(output, update=False):
    current = declarations(output)
    baseline = ROOT / "api/avatcado.api"
    if update:
        baseline.parent.mkdir(exist_ok=True)
        baseline.write_text(current)
    else:
        check_api(baseline.read_text(), current)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--update", action="store_true")
    args = parser.parse_args()
    subprocess.run(
        ["cargo", "doc", "--no-deps", "--locked", "--all-features"],
        check=True,
        cwd=ROOT,
    )
    verify(ROOT / "target/doc/avatcado", args.update)
