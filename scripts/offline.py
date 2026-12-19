"""Stage an exact local crate and locked test runner. No network or Cargo invocations."""

import argparse
from pathlib import Path

from verify import stage

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", required=True, type=Path)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    stage(args.archive, args.sha256, args.out)
