/// Machine-readable action ledger matching `frontends/scene-contract/actionLedger.ts`
/// and `tools/rf/action_ledger.py`.
class ActionLedgerEntry {
  const ActionLedgerEntry({
    required this.sequence,
    required this.action,
    required this.result,
    this.error,
  });

  final int sequence;
  final String action;
  final String result;
  final String? error;
}

String _sanitizeLedgerField(String value) =>
    value.replaceAll(RegExp(r'[|\r\n]+'), ' ').trim();

String encodeActionLedger(List<ActionLedgerEntry> entries, int omitted) {
  final safeOmitted = omitted < 0 ? 0 : omitted;
  final lines = <String>['omitted=$safeOmitted'];
  for (final entry in entries) {
    lines.add(
      <String>[
        entry.sequence.toString(),
        _sanitizeLedgerField(entry.action),
        _sanitizeLedgerField(entry.result),
        _sanitizeLedgerField(entry.error ?? ''),
      ].join('|'),
    );
  }
  return lines.join('\n');
}
