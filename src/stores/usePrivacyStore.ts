/**
 * Privacy mode: hides personal / sensitive identifiers (emails, usernames,
 * credential file names) across the whole UI. Persisted locally only.
 */

import { create } from 'zustand';
import { createJSONStorage, persist } from 'zustand/middleware';
import { optionalLocalStorage } from '@/services/storage/optionalLocalStorage';

export const STORAGE_KEY_PRIVACY = 'cli-proxy-privacy-mode';

interface PrivacyState {
  enabled: boolean;
  setEnabled: (enabled: boolean) => void;
  toggle: () => void;
}

export const usePrivacyStore = create<PrivacyState>()(
  persist(
    (set) => ({
      enabled: false,
      setEnabled: (enabled) => set({ enabled }),
      toggle: () => set((state) => ({ enabled: !state.enabled })),
    }),
    {
      name: STORAGE_KEY_PRIVACY,
      // Browser policy may deny storage; privacy mode still works for the session.
      storage: createJSONStorage(() => optionalLocalStorage),
      partialize: (state) => ({ enabled: state.enabled }),
    }
  )
);
