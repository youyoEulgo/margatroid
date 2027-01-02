// Snapshot this preference on import. Already attached images keep their original encoding.
const key = 'margatroid.originalImages';
export function originalImages(): boolean {
  try {
    return window.localStorage.getItem(key) === 'true';
  } catch {
    return false;
  }
}
export function setOriginalImages(enabled: boolean): boolean {
  try {
    window.localStorage.setItem(key, String(enabled));
    return true;
  } catch {
    return false;
  }
}
