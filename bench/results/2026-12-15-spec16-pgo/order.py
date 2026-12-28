"""Emit a deterministic LLD ordering file from an LLVM IR instrumentation profile."""
import re
import subprocess
import sys


def hot_symbols(lines):
    counts = {}
    name = None
    for line in lines:
        if line.startswith("  ") and not line.startswith("    ") and line.rstrip().endswith(":"):
            name = line.strip()[:-1].rsplit(";", 1)[-1]
        elif name and "Block counts: [" in line:
            if re.fullmatch(r"[A-Za-z_.$][A-Za-z_.$0-9]*", name):
                peak = max(map(int, re.findall(r"\d+", line)), default=0)
                if peak:
                    counts[name] = max(counts.get(name, 0), peak)
            name = None
    return sorted(counts, key=lambda key: (-counts[key], key))


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("usage: order.py LLVM_PROFDATA INPUT.profdata")
    with subprocess.Popen([sys.argv[1], "show", "--all-functions", "--counts", sys.argv[2]],
                          stdout=subprocess.PIPE, text=True) as process:
        symbols = hot_symbols(process.stdout)
        if process.wait() or not symbols:
            sys.exit("failed to read nonzero block counts from profile")
    print("\n".join(symbols))
