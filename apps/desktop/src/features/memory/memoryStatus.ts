/**
 * One predicate for "the indexer is running", shared by the memory views.
 *
 * The status string has three spellings for one state (`indexing`, the
 * transitional `starting`, and the legacy `Active`) and each view used to
 * repeat the same three-way comparison. A view that missed one of them showed
 * an idle panel while the indexer was running, so the comparison lives here and
 * every memory surface asks the same question.
 */
export function isIndexingStatus(status: string | null | undefined): boolean {
  return status === 'indexing' || status === 'starting' || status === 'Active';
}
