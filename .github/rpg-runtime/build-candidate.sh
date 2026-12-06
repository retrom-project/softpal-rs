#!/usr/bin/env bash
set -euo pipefail
retrom_core_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
exec python3 "$retrom_core_root/scripts/retrom/build.py" "${1:?absolute empty output directory required}"
