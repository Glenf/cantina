import { CantinaRequestError, errorMessage, HttpWsTransport } from '#lib/state/transport.ts';
import type { SettingsPatch, SettingsSession, SettingsView } from '#lib/types/cantina.ts';

const DEVICE_NAME_RE = /^[A-Za-z0-9 ._-]{1,50}$/;

/** Mirrors `check_device_name` in backend/src/settings.rs. */
export function validateDeviceName(name: string): string | null {
  if (name.length === 0) {
    return 'Name cannot be empty.';
  }
  if (name.length > 50 || !DEVICE_NAME_RE.test(name)) {
    return 'Use 1 to 50 letters, digits, spaces, ".", "_" or "-".';
  }
  return null;
}

export function describeSettingsError(error: unknown): string {
  if (error instanceof CantinaRequestError && error.problem?.code === 'wrong_pin') {
    return 'Wrong PIN.';
  }
  return errorMessage(error);
}

class SettingsStore {
  private readonly api = new HttpWsTransport();

  session = $state<SettingsSession | null>(null);
  view = $state<SettingsView | null>(null);
  clockOffsetMs = $state(0);
  failure = $state('');

  get unlocked(): boolean {
    return this.session?.logged_in === true && this.view !== null;
  }

  async refresh(): Promise<void> {
    try {
      const result = await this.api.getSettingsSession();
      this.session = result.session;
      this.clockOffsetMs = result.clockOffsetMs;
      this.view = result.session.logged_in ? await this.api.getSettings() : null;
      this.failure = '';
    } catch (error) {
      this.view = null;
      this.failure = describeSettingsError(error);
    }
  }

  async unlock(pin: string): Promise<string | null> {
    try {
      if (this.session?.pin_set !== true) {
        await this.api.setFirstPin(pin);
      }
      await this.api.startSettingsSession(pin);
      await this.refresh();
      return null;
    } catch (error) {
      await this.refresh();
      return describeSettingsError(error);
    }
  }

  async lock(): Promise<void> {
    try {
      await this.api.endSettingsSession();
    } catch (error) {
      this.failure = describeSettingsError(error);
    }
    await this.refresh();
  }

  /** Patches settings and updates `view`. Re-throws on error; refreshes on non-400 errors. */
  async patch(changes: SettingsPatch): Promise<SettingsView> {
    try {
      const updated = await this.api.patchSettings(changes);
      this.view = updated;
      this.failure = '';
      return updated;
    } catch (error) {
      if (error instanceof CantinaRequestError && error.status === 401) {
        await this.refresh();
        this.failure = 'Settings were locked. Enter the PIN.';
      } else if (!(error instanceof CantinaRequestError && error.status === 400)) {
        await this.refresh();
      }
      throw error;
    }
  }

  async changePin(currentPin: string, newPin: string): Promise<void> {
    try {
      await this.api.changePin(currentPin, newPin);
    } catch (error) {
      const code = error instanceof CantinaRequestError ? error.problem?.code : undefined;
      if (code === 'unauthorized') {
        await this.refresh();
        this.failure = 'Settings were locked. Enter the PIN.';
      }
      throw error;
    }
  }
}

export const settingsStore = new SettingsStore();
