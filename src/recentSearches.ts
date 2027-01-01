export const recentSearchesKey = "orca.recentSearches";
export const maxRecentSearches = 8;

export function loadRecentSearches(): string[] {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(recentSearchesKey) ?? "[]");
    return Array.isArray(stored) ? stored.filter((item): item is string => typeof item === "string").slice(0, maxRecentSearches) : [];
  } catch {
    return [];
  }
}

export function rememberSearch(recent: string[], term: string): string[] {
  const next = [term, ...recent.filter((item) => item !== term)].slice(0, maxRecentSearches);
  localStorage.setItem(recentSearchesKey, JSON.stringify(next));
  return next;
}
