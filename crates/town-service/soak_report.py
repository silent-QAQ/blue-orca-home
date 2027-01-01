"""Read a running or finished --soak log without touching game state."""
import json, sys
from collections import Counter
from pathlib import Path


def activity_windows(samples, max_gap=25, idle_limit=300):
    """Estimate stationary intervals conservatively from consecutive observations."""
    windows = []
    idle_start = None
    gaps = 0
    waiting = 0
    longest = 0
    for a, b in zip(samples, samples[1:]):
        delta = b['seconds'] - a['seconds']
        if not 0 < delta <= max_gap:
            gaps += 1
            idle_start = None
            continue
        if a['working'] and b['working']:
            waiting += delta
        if (a['working'] or b['working'] or any(a[k] != b[k] for k in
                ('position', 'items', 'balance', 'home'))):
            idle_start = None
            continue
        if idle_start is None:
            idle_start = a['seconds']
        length = round(b['seconds'] - idle_start, 2)
        longest = max(length, longest)
        if length >= idle_limit:
            if not windows or windows[-1]['start'] != idle_start:
                windows.append({'start': idle_start})
            windows[-1].update(end=b['seconds'], seconds=length, reason=b.get('reason'))
    return dict(stationary_review=windows, longest_stationary_s=longest,
                observed_work_s=round(waiting, 2), sampling_gaps=gaps)


def loaded_windows(events, min_seconds=600, max_gap=25):
    """Flag sustained wood/stone loads for review, not proof of a missed sale.

    Observations aggregate batches. Exclude house construction supplies once
    saving is complete, and split on sales, restarts and missing samples.
    """
    windows = []
    start = previous = None
    gathered = 0
    for e in events:
        if e['event'] == 'action':
            if e['kind'] == 'market.sell':
                start = previous = None
            elif e['kind'] == 'work.gather' and start is not None:
                gathered += 1
            continue
        if e['event'] != 'sample':
            continue
        at = e['seconds']
        groups = sum(e['items'].get(k, 0) // 4 for k in ('wood', 'stone'))
        # A fully stocked resident switches to house hunting even below the
        # cash threshold. This inventory is protected, not a delayed sale.
        has_kit = e['items'].get('wood', 0) >= 40 and e['items'].get('stone', 0) >= 20
        if e['home'] or has_kit or e['balance'] >= 250 or groups < 5:
            start = previous = None
            continue
        if previous is None or not 0 < at - previous <= max_gap:
            start, gathered = at, 0
        previous = at
        if at - start >= min_seconds and gathered:
            if not windows or windows[-1]['start'] != start:
                windows.append(dict(start=start))
            windows[-1].update(end=at, seconds=round(at-start, 2),
                               gather_starts=gathered, estimated_groups=groups,
                               last_position=e['position'])
    return windows


def restart_gains(events, restart, max_gap=25):
    """Match accepted actions to later positive deltas, not to reconnects.

    The first post-restart snapshot is a baseline. A job already running
    then is not evidence of newly initiated production. Sales are instant;
    gathering can span several samples. These observations are not a ledger.
    """
    result = dict(new_gather_gain=None, new_sale_gain=None)
    if restart is None:
        return result
    previous = gather = None
    sales = []
    for event in events:
        at = event['seconds']
        if at <= restart:
            continue
        if event['event'] == 'action' and previous is not None:
            if event['kind'] == 'work.gather' and gather is None:
                gather = at
            elif event['kind'] == 'market.sell':
                sales.append(at)
            continue
        if event['event'] != 'sample':
            continue
        if previous is not None and 0 < at - previous['seconds'] <= max_gap:
            if gather is not None and result['new_gather_gain'] is None:
                gained = Counter(event['items']) - Counter(previous['items'])
                if gained and (gather <= previous['seconds'] or not previous['working']):
                    result['new_gather_gain'] = dict(action_s=gather, observed_s=at,
                        delay_s=round(at-restart, 2), items=dict(gained))
            if sales and result['new_sale_gain'] is None:
                income = event['balance'] - previous['balance']
                if income > 0:
                    # A wallet sample measures the entire interval. Never assign
                    # a combined increase to the last of several sales.
                    result['new_sale_gain'] = dict(
                        action_s=sales[0] if len(sales) == 1 else None,
                        sale_times_s=sales.copy(), interval_start_s=previous['seconds'],
                        observed_s=at, delay_s=round(at-restart, 2), coins=income)
        else:
            gather = None
        if not event['working']:
            gather = None
        sales.clear()
        previous = event
    return result


def event_stream(lines):
    """Read adjacent JSON objects without guessing where a damaged object ends."""
    decoder = json.JSONDecoder()
    for line in lines:
        rest = line.strip()
        while rest:
            try:
                event, end = decoder.raw_decode(rest)
            except ValueError:
                break
            yield event
            rest = rest[end:].lstrip()


def report(lines):
    residents = {}
    restart = None
    for event in event_stream(lines):
        if not isinstance(event, dict) or not {'seconds', 'user', 'event'} <= event.keys():
            continue
        who, at, kind = event['user'], event['seconds'], event['event']
        if kind == 'restart':
            restart = at
            continue
        residents.setdefault(who, []).append(event)
    output = {'restart_s':restart, 'residents':{}}
    for who, events in residents.items():
        samples = [e for e in events if e['event']=='sample']
        if not samples:
            continue
        actions = [e for e in events if e['event']=='action']
        summary = next((e for e in events if e['event']=='summary'), {})
        after = [e for e in actions if restart is not None and e['seconds']>restart and not e['kind'].startswith(('move.', 'control.'))]
        after_samples = [e for e in samples if restart is not None and e['seconds']>restart]
        before = [e for e in samples if restart is not None and e['seconds']<=restart]
        boundary_change = bool(before and after_samples and any(
            before[-1][k] != after_samples[0][k] for k in ('items', 'balance')))
        changes = [b['seconds'] for a,b in zip(after_samples,after_samples[1:]) if a['items']!=b['items'] or a['balance']!=b['balance']]
        sales = [e for e in after if e['kind'] == 'market.sell']
        reconnect = next((e.get('delay') for e in events if e['event']=='reconnected'
                          and restart is not None and e['seconds']>restart), None)
        recovery = dict(
            loaded_review=(loaded_windows(events) if restart is None else
                           loaded_windows([e for e in events if e['seconds'] <= restart]) +
                           loaded_windows([e for e in events if e['seconds'] > restart])),
            reconnect_s=reconnect,
            post_restart_sales=len(sales) if restart is not None else None,
            first_post_restart_sale_s=sales[0]['seconds'] if sales else None,
            post_restart_net_coins=(after_samples[-1]['balance'] - after_samples[0]['balance']
                                    if len(after_samples)>1 else None),
            verified_sales_total=summary.get('verified_sales'),
            official_income_total=summary.get('official_income'),
        )
        trail=[]; walks=0; longest=0; loops=0
        for e in actions:
            if e['kind']!='move.step':
                trail.clear(); walks=0
                continue
            walks+=1; longest=max(longest,walks)
            trail.append(tuple(e['delta']))
            trail=trail[-10:]
            if len(trail)==10 and all(a[0]==-b[0] and a[1]==-b[1] for a,b in zip(trail,trail[1:])):
                loops+=1; trail.clear()
        output['residents'][who] = dict(**recovery, **activity_windows(samples), **restart_gains(events, restart), boundary_change=boundary_change, net_coins=samples[-1]['balance']-samples[0]['balance'], last_s=samples[-1]['seconds'],summary_seen=bool(summary),actions=Counter(e['kind'] for e in actions),errors=Counter(e['code'] for e in events if e['event']=='rejected'),first_sale=next((e['seconds'] for e in actions if e['kind']=='market.sell'),None),home=next((e['seconds'] for e in samples if e['home']),None),min_coins=min(e['balance'] for e in samples),coins=samples[-1]['balance'],items=samples[-1]['items'],weather=sorted({s['weather'] for s in samples}),longest_walk=longest,oscillations=loops,flags=summary.get('flags'),post_restart_action=after[0]['kind'] if after else None,action_delay_s=round(after[0]['seconds']-restart,2) if after else None,asset_change_delay_s=round(changes[0]-restart,2) if changes else None)
    return output

if __name__=='__main__':
    with Path(sys.argv[1]).open(encoding='utf-8-sig',errors='replace') as log:
        print(json.dumps(report(log),ensure_ascii=False,indent=2))
