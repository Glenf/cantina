import { expect, test } from 'vite-plus/test';
import { CantinaRequestError } from '#lib/state/transport.ts';
import { isNetworkFailure, needsConfirm, waitForCantina } from '#lib/state/wifiSwitch.ts';
import type { WifiView } from '#lib/types/cantina.ts';

const view = (over: Partial<WifiView>): WifiView => ({
  present: true,
  lan_connected: false,
  hostname: 'cantina',
  current: 'Home',
  networks: [],
  saved: [],
  ...over,
});

test('without Ethernet a connect and a forget of the current network confirm', () => {
  const w = view({});
  expect(needsConfirm(w, 'connect', 'Other')).toBe(true);
  expect(needsConfirm(w, 'forget', 'Home')).toBe(true);
});

test('a forget of a network that is not current does not confirm', () => {
  expect(needsConfirm(view({}), 'forget', 'Other')).toBe(false);
});

test('with Ethernet nothing confirms', () => {
  const w = view({ lan_connected: true });
  expect(needsConfirm(w, 'connect', 'Other')).toBe(false);
  expect(needsConfirm(w, 'forget', 'Home')).toBe(false);
});

test('only a request with no answer is a network failure', () => {
  expect(isNetworkFailure(new CantinaRequestError('x'))).toBe(true);
  expect(isNetworkFailure(new CantinaRequestError('x', 500))).toBe(false);
  expect(isNetworkFailure(new Error('x'))).toBe(false);
});

function io(answers: Array<WifiView | CantinaRequestError>, onSleep = () => {}) {
  let calls = 0;
  return {
    calls: () => calls,
    getWifi: async () => {
      const next = answers[calls++];
      if (next === undefined || next instanceof CantinaRequestError) {
        throw next ?? down();
      }
      return next;
    },
    sleep: async () => onSleep(),
  };
}
const down = () => new CantinaRequestError('unable to reach');

test('retries after two failures; target current means connected', async () => {
  const t = io([down(), down(), view({ current: 'Guest' })]);
  const out = await waitForCantina('Guest', t, new AbortController().signal);
  expect(out.kind).toBe('connected');
  expect(t.calls()).toBe(3);
});

test('another network current means not joined', async () => {
  const t = io([down(), down(), view({ current: 'Home' })]);
  const out = await waitForCantina('Guest', t, new AbortController().signal);
  expect(out.kind).toBe('not_joined');
});

test('a 401 means the session expired', async () => {
  const t = io([down(), new CantinaRequestError('no', 401)]);
  expect((await waitForCantina('Guest', t, new AbortController().signal)).kind).toBe('expired');
});

test('cancel stops the retries', async () => {
  const stop = new AbortController();
  const t = io([down(), down(), down(), down()], () => stop.abort());
  expect((await waitForCantina('Guest', t, stop.signal)).kind).toBe('cancelled');
  expect(t.calls()).toBe(1);
});
