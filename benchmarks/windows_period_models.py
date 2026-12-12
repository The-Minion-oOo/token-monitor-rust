"""Dated model fixture for the isolated Windows Hub comparison."""

from datetime import datetime, timedelta
import math
import uuid

from windows_baseline import claude_turn, json_lines

FREE = 'fixture-free-6172'
PREVIOUS = 'fixture-prev-6172'
UNKNOWN = 'fixture-unknown-6172'
SONNET = 'claude-sonnet-4-6'
GPT = 'gpt-5.4'
CALENDAR_PRICES = {
    FREE: {'input_cost_per_token': 0.0, 'output_cost_per_token': 0.0},
    PREVIOUS: {'input_cost_per_token': 5e-6, 'output_cost_per_token': 10e-6},
}


def add_calendar_turns(root):
    today = datetime.now().replace(hour=0, minute=0, second=0, microsecond=0)
    first = today.replace(day=1)
    turns = [(today, FREE, 42, 8), (today, UNKNOWN, 21, 9),
             (first - timedelta(days=1), PREVIOUS, 70, 30)]
    if first < today:
        turns.append((first, SONNET, 150, 60))
    for date, model, inputs, outputs in turns:
        stamp = date.astimezone()
        session = str(uuid.uuid5(uuid.NAMESPACE_URL, f'calendar-models/{model}/{stamp.date()}'))
        record = claude_turn(stamp, session, 1)
        record['message'].update(model=model, usage={'input_tokens': inputs, 'output_tokens': outputs})
        json_lines(root / 'home' / '.claude' / 'projects' / 'benchmark' / f'{session}.jsonl', [record])
    return sum(inputs + outputs for _, _, inputs, outputs in turns)


def verify_costs(actual, expected):
    if actual.keys() != expected.keys() or any(
            not math.isclose(actual[k], v, rel_tol=1e-12, abs_tol=1e-14) for k, v in expected.items()):
        raise ValueError(f'Model costs differ: got {actual}, expected {expected}')


def verify_calendar(periods, engine):
    for key in ('today', 'month', 'allTime'):
        period = periods[key]
        sonnet_turns = 2 if key != 'today' and datetime.now().day != 1 else 1
        tokens = {SONNET: 210 * sonnet_turns, FREE: 50, UNKNOWN: 30, GPT: 140}
        costs = {SONNET: 0.00135 * sonnet_turns, GPT: 0.00085}
        if key == 'allTime':
            tokens.update({PREVIOUS: 100, UNKNOWN: 240})
            costs[PREVIOUS] = 0.00065
        if engine == 'rust':
            costs[FREE] = 0.0
        clients = {'codex': {GPT: tokens[GPT]},
                   'claude': {k: v for k, v in tokens.items() if k != GPT}}
        if period['models'] != tokens or period['clientModels'] != clients:
            raise ValueError(f'{engine} {key} model rows differ from fixture: {period}')
        if period['totalTokens'] != sum(tokens.values()) or period['clients'] != {
                client: sum(rows.values()) for client, rows in clients.items()}:
            raise ValueError(f'{engine} {key} token totals differ from fixture: {period}')
        verify_costs(period['modelCosts'], costs)
        verify_costs({'total': period['costUsd']}, {'total': sum(costs.values())})
        client_costs = {}
        for client, rows in clients.items():
            expected = {k: costs[k] for k in rows if k in costs}
            verify_costs(period['clientModelCosts'][client], expected)
            client_costs[client] = sum(expected.values())
        verify_costs(period['clientCosts'], client_costs)
        if engine == 'rust':
            unpriced = {UNKNOWN: tokens[UNKNOWN]}
            if (period['unpricedTokens'] != tokens[UNKNOWN]
                    or period['clientUnpricedTokens'] != {'codex': 0, 'claude': tokens[UNKNOWN]}
                    or period['modelUnpricedTokens'] != unpriced
                    or period['clientModelUnpricedTokens'] != {'claude': unpriced}):
                raise ValueError(f'Rust {key} unpriced counts differ from fixture: {period}')
