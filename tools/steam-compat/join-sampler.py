#!/usr/bin/env -S python3 -I
"""Join timestamped frame summaries and present-gap events to sampler rows."""
import argparse
import csv
import datetime as dt
import re

STAMP = re.compile(r'^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z)')
HEADER = re.compile(r'^\d\d:\d\d:\d\d ---- (?:run|runinprefix|waitforexitandrun) ')
FRAME = re.compile(r'frame times:.*?max ([\d.]+) ms; over 50/100/250/1000 ms: \d+/\d+/(\d+)/\d+')
PRESENT = re.compile(r'(?:present.*?(?:gap|stall)|(?:gap|stall).*?present).*?([\d.]+)\s*ms', re.I)

def timestamp(s):
    return dt.datetime.fromisoformat(s.replace('Z', '+00:00'))

def samples(path):
    runs = []
    with open(path, encoding='utf-8') as f:
        reader = None
        for line in f:
            if HEADER.match(line):
                runs.append((line.rstrip('\n'), []))
                reader = None
            elif runs and reader is None and line.startswith('utc\t'):
                reader = line.rstrip('\n').split('\t')
            elif runs and reader and line.strip():
                row = dict(zip(reader, next(csv.reader([line], delimiter='\t'))))
                try:
                    runs[-1][1].append((timestamp(row['utc']), row))
                except (KeyError, ValueError):
                    continue
    return runs

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('log')
    parser.add_argument('tsv')
    parser.add_argument('--radius', type=float, default=2, help='seconds around a gap/window (default 2)')
    args = parser.parse_args()
    runs = samples(args.tsv)
    used = set()
    current = []
    previous = None
    with open(args.log, encoding='utf-8', errors='replace') as f:
        for line in f:
            if HEADER.match(line):
                header = line.rstrip('\n')
                current = []
                for i, (name, rows) in enumerate(runs):
                    if i not in used and name == header:
                        current = rows
                        used.add(i)
                        break
                previous = None
                continue
            stamp = STAMP.match(line)
            if not stamp:
                continue
            t = timestamp(stamp.group(1))
            frame = FRAME.search(line)
            event = PRESENT.search(line)
            if frame:
                start = previous or (t - dt.timedelta(seconds=5))
                previous = t
                if int(frame.group(2)) == 0:
                    continue
                print(f'Frame window {start.isoformat()} .. {t.isoformat()} (count >250ms={frame.group(2)}, max={frame.group(1)}ms; exact gap times unknown)')
            elif event and float(event.group(1)) > 250:
                start = t - dt.timedelta(milliseconds=float(event.group(1)))
                print(f'Present gap ending {t.isoformat()} duration={event.group(1)}ms')
            else:
                continue
            pad = dt.timedelta(seconds=args.radius)
            found = [(when, row) for when, row in current if start-pad <= when <= t+pad]
            if not found:
                print('  no matching samples')
            for _, row in found:
                print('  ' + ' '.join(f'{k}={v}' for k, v in row.items() if v != ''))

if __name__ == '__main__':
    main()
