import { CantinaRequestError } from '#lib/state/transport.ts';
import type { WifiView } from '#lib/types/cantina.ts';

/** Client limit for a connect request; the server itself waits at most ~35 s. */
export const CONNECT_LIMIT_MS = 45_000;
const RETRY_EVERY_MS = 3000;
const TRY_LIMIT_MS = 5000;

/** Warn only when Ethernet is not carrying the browser, and the action may drop the current network. */
export function needsConfirm(wifi: WifiView, action: 'connect' | 'forget', ssid: string): boolean {
  if (wifi.lan_connected) {
    return false;
  }
  return action === 'connect' || wifi.current === ssid;
}

export function settingsUrl(wifi: WifiView): string {
  return `http://${wifi.hostname}.local/settings`;
}

export function confirmText(wifi: WifiView, action: 'connect' | 'forget', ssid: string): string {
  return action === 'connect'
    ? `Cantina may leave this network. If it joins ${ssid}, open ${settingsUrl(wifi)} on that network.`
    : `Cantina will leave ${ssid} and may be unreachable until it joins another network. Open ${settingsUrl(wifi)} on the network it joins.`;
}

export function switchingText(wifi: WifiView, ssid: string): string {
  return `Cantina is switching to ${ssid}. If it joined, open ${settingsUrl(wifi)} on that network. Trying to reach it here…`;
}

/** A request that got no answer at all (fetch threw or was aborted), as opposed to an HTTP error. */
export function isNetworkFailure(error: unknown): boolean {
  return error instanceof CantinaRequestError && error.status === null;
}

export type SwitchOutcome =
  | { kind: 'connected' | 'not_joined'; wifi: WifiView }
  | { kind: 'expired' | 'cancelled' };

export interface SwitchIo {
  getWifi: (signal: AbortSignal) => Promise<WifiView>;
  sleep: (ms: number) => Promise<void>;
}

/** Polls the Wi-Fi view until Cantina answers; tells whether it joined `target`. */
export async function waitForCantina(
  target: string,
  io: SwitchIo,
  cancel: AbortSignal,
): Promise<SwitchOutcome> {
  while (!cancel.aborted) {
    try {
      const wifi = await io.getWifi(AbortSignal.any([cancel, AbortSignal.timeout(TRY_LIMIT_MS)]));
      if (!cancel.aborted) {
        return { kind: wifi.current === target ? 'connected' : 'not_joined', wifi };
      }
    } catch (error) {
      if (!cancel.aborted && error instanceof CantinaRequestError && error.status === 401) {
        return { kind: 'expired' };
      }
    }
    await io.sleep(RETRY_EVERY_MS);
  }
  return { kind: 'cancelled' };
}
