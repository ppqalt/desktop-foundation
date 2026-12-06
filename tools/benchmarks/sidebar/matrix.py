#!/usr/bin/env python3
"""Alternate owned frontend scheduling profiles; never alter the desktop service."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import time

PROFILES = [(0, 100), (-5, 100), (-10, 100), (0, 500), (0, 1000)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--live', action='store_true')
    parser.add_argument('--loads', nargs='+', choices=['idle', 'cpu', 'gpu'], default=['idle', 'cpu', 'gpu'])
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    for load in args.loads:
        for repeat in range(5):
            ordered = PROFILES[repeat:] + PROFILES[:repeat]
            for nice, weight in ordered:
                output = args.output / f'{load}-r{repeat}-n{nice}-w{weight}.json'
                command = [sys.executable, str(Path(__file__).with_name('bench.py')),
                           '--retain', '--runs', '1', '--count', '8', '--load', load,
                           '--nice', str(nice), '--weight', str(weight), '--output', str(output)]
                if args.live:
                    command.append('--live')
                started = time.monotonic()
                result = subprocess.run(command, capture_output=True, text=True, timeout=100)
                if result.returncode:
                    output.with_suffix('.error').write_text(result.stdout + result.stderr)
                    raise RuntimeError(f'{load}, nice {nice}, weight {weight} failed: {output.with_suffix(".error")}')
                print(json.dumps({'load': load, 'repeat': repeat, 'nice': nice, 'weight': weight,
                                  'elapsed_s': round(time.monotonic() - started, 2), 'output': str(output)}), flush=True)


if __name__ == '__main__':
    main()
