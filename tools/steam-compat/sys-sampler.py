#!/usr/bin/env python3
"""Best-effort, bounded per-launch Linux telemetry; see SAMPLER.md."""
import datetime
import glob
import os
import sys
import time

LIMIT = 16 * 1024 * 1024
PROC = '/proc'

def read(path):
    try:
        with open(path, encoding='ascii') as f:
            return f.read()
    except (OSError, UnicodeError):
        return ''

def fields(text):
    out = {}
    for line in text.splitlines():
        parts = line.replace(':', ' ').split()
        if len(parts) >= 2:
            out[parts[0]] = parts[1]
    return out

def number(value):
    try:
        return int(value)
    except (ValueError, TypeError):
        return None

def descendants(root):
    parents, names = {}, {}
    for path in glob.iglob(PROC + '/[0-9]*/stat'):
        text = read(path)
        try:
            pid = int(path.split('/')[2])
            end = text.rindex(')')
            names[pid] = text[text.index('(')+1:end].lower()
            parents[pid] = int(text[end+2:].split()[1])
        except (ValueError, IndexError):
            continue
    tree = {root}
    for _ in range(64):
        added = {p for p, parent in parents.items() if parent in tree} - tree
        if not added:
            break
        tree.update(added)
    games = {p for p in tree if names.get(p) == 'victory.exe'}
    members = set(games)
    for _ in range(64):
        added = {p for p, parent in parents.items() if parent in members} - members
        if not added:
            break
        members.update(added)
    return games, members

def sample(root, vmkeys, prev, previous_time):
    result = {}
    games, members = descendants(root)
    result['game_pids'] = ','.join(map(str, sorted(games)))
    # RSS fields are sums over the main process(es) and their descendants; shared
    # pages can be counted more than once, as in /proc status itself.
    for field, col in [('VmRSS', 'process_rss_kib'), ('RssShmem', 'process_shmem_kib'), ('VmSwap', 'process_swap_kib')]:
        vals = [number(fields(read(f'{PROC}/{p}/status')).get(field)) for p in members]
        result[col] = sum(v for v in vals if v is not None) if any(v is not None for v in vals) else ''
    cgroups = set()
    for p in games:
        for line in read(f'{PROC}/{p}/cgroup').splitlines():
            if line.startswith('0::'):
                cgroups.add(line[3:])
    for field, col in [('anon', 'cgroup_anon_bytes'), ('file', 'cgroup_file_bytes'), ('shmem', 'cgroup_shmem_bytes')]:
        vals = [number(fields(read('/sys/fs/cgroup' + c + '/memory.stat')).get(field)) for c in cgroups]
        result[col] = sum(v for v in vals if v is not None) if any(v is not None for v in vals) else ''
    mem = fields(read(PROC + '/meminfo'))
    result['mem_available_kib'] = mem.get('MemAvailable', '')
    total, free = number(mem.get('SwapTotal')), number(mem.get('SwapFree'))
    result['swap_used_kib'] = total - free if total is not None and free is not None else ''
    vm = fields(read(PROC + '/vmstat'))
    now = time.monotonic()
    for k in vmkeys:
        v = number(vm.get(k))
        old = prev.get(k)
        result[k + '_per_s'] = round((v-old)/(now-previous_time), 2) if v is not None and old is not None and v >= old and previous_time is not None else ''
        if v is not None:
            prev[k] = v
    for resource in ('memory', 'io', 'cpu'):
        for line in read(PROC + '/pressure/' + resource).splitlines():
            parts = line.split()
            if not parts or parts[0] not in ('some', 'full'):
                continue
            d = dict(x.split('=', 1) for x in parts[1:] if '=' in x)
            key = 'psi_' + resource + '_' + parts[0]
            result[key + '_avg10_pct'] = d.get('avg10', '')
            v = number(d.get('total'))
            old = prev.get(key)
            result[key + '_delta_us'] = v-old if v is not None and old is not None and v >= old else ''
            if v is not None:
                prev[key] = v
    # Stable per-device columns prevent summing independent devices/counters.
    for path in glob.glob('/sys/block/zram*/mm_stat'):
        name = path.split('/')[-2]
        vals = read(path).split()
        for i, suffix in enumerate(('orig_bytes', 'compr_bytes', 'mem_used_bytes')):
            if len(vals) > i:
                result[name + '_' + suffix] = vals[i]
    for path in glob.glob('/sys/class/drm/card[0-9]*/device/mem_info_vram_used'):
        card = path.split('/')[4]
        for kind in ('vram', 'gtt'):
            result[card + '_' + kind + '_used_bytes'] = read(path.replace('vram', kind)).strip()
    # One DRM client may have many fds (and may be inherited by children).
    clients = {}
    for pid in members:
        for path in glob.iglob(f'{PROC}/{pid}/fdinfo/*'):
            d = fields(read(path))
            cid, device = d.get('drm-client-id'), d.get('drm-pdev')
            if cid is None or device is None:
                continue
            key = (device, cid)
            vals = {}
            text = read(path)
            for line in text.splitlines():
                p = line.split()
                if len(p) >= 2 and p[0].rstrip(':') in ('drm-memory-vram', 'drm-memory-gtt', 'drm-memory-cpu', 'drm-engine-gfx'):
                    n = number(p[1])
                    if n is not None:
                        vals[p[0].rstrip(':')] = n * (1024 if len(p) > 2 and p[2] == 'KiB' else 1)
            if key not in clients or len(vals) > len(clients[key]):
                clients[key] = vals
    for field, col in [('drm-memory-vram', 'drm_vram_bytes'), ('drm-memory-gtt', 'drm_gtt_bytes'), ('drm-memory-cpu', 'drm_cpu_bytes'), ('drm-engine-gfx', 'drm_gfx_ns')]:
        vals = [v[field] for v in clients.values() if field in v]
        result[col] = sum(vals) if vals else ''
    return result, now

def main():
    root, output, header = int(sys.argv[1]), sys.argv[2], sys.argv[3]
    vmkeys = sorted(k for k in fields(read(PROC + '/vmstat')) if k in ('pswpin', 'pswpout', 'pgmajfault') or k.startswith(('pgscan_', 'pgsteal_')))
    dynamic = sorted([p.split('/')[-2] + '_' + s for p in glob.glob('/sys/block/zram*/mm_stat') for s in ('orig_bytes', 'compr_bytes', 'mem_used_bytes')] + [p.split('/')[4] + '_' + s + '_used_bytes' for p in glob.glob('/sys/class/drm/card[0-9]*/device/mem_info_vram_used') for s in ('vram', 'gtt')])
    cols = ['utc', 'game_pids', 'process_rss_kib', 'process_shmem_kib', 'process_swap_kib', 'cgroup_anon_bytes', 'cgroup_file_bytes', 'cgroup_shmem_bytes', 'mem_available_kib', 'swap_used_kib'] + [k + '_per_s' for k in vmkeys] + [f'psi_{r}_{s}_{suffix}' for r in ('memory', 'io', 'cpu') for s in ('some', 'full') for suffix in ('avg10_pct', 'delta_us')] + dynamic + ['drm_vram_bytes', 'drm_gtt_bytes', 'drm_cpu_bytes', 'drm_gfx_ns']
    prev, last = {}, None
    with open(output, 'a', encoding='utf-8', buffering=1) as f:
        preamble = header + '\n' + '\t'.join(cols) + '\n'
        if f.tell() + len(preamble.encode()) > LIMIT:
            return
        f.write(preamble)
        while os.getppid() == root:
            started = time.monotonic()
            data, last = sample(root, vmkeys, prev, last)
            data['utc'] = datetime.datetime.now(datetime.timezone.utc).isoformat(timespec='milliseconds').replace('+00:00', 'Z')
            row = '\t'.join(str(data.get(c, '')) for c in cols) + '\n'
            if f.tell() + len(row.encode()) > LIMIT:
                break
            f.write(row)
            time.sleep(max(0, 1 - (time.monotonic() - started)))

if __name__ == '__main__':
    try:
        main()
    except Exception:
        pass
