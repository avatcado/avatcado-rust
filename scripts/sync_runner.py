"""Refresh the test runner after a root lock update without resolving packages."""

import tomllib

from verify import ROOT, check_locks


def refresh(root, runner):
    # The runner adds exactly one local package to the SDK dependency graph.
    marker = "[[package]]\n"
    sdk = marker + 'name = "avatcado"\n'
    consumer = marker + 'name = "avatcado-consumer"\n'
    if root.count(sdk) != 1 or consumer in root or runner.count(consumer) != 1:
        raise ValueError("Unexpected local packages in Cargo locks")
    start = runner.index(consumer)
    block = runner[start:runner.index(marker, start + len(consumer))]
    position = root.index(marker, root.index(sdk) + len(sdk))
    result = root[:position] + block + root[position:]
    source = tomllib.loads(root)
    target = tomllib.loads(result)
    local = tomllib.loads(block)["package"][0]
    if source["version"] != 4 or set(local) != {"name", "version", "dependencies"}:
        raise ValueError("Expected Cargo lock v4 and a local consumer")
    check_locks(source["package"], target["package"])
    return result


if __name__ == "__main__":
    path = ROOT / "scripts/runner/Cargo.lock"
    previous = path.read_text()
    updated = refresh((ROOT / "Cargo.lock").read_text(), previous)
    if updated != previous:
        path.write_text(updated)
