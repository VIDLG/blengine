/// Machine-readable status projection matching `frontends/scene-contract/runStatus.ts`
/// and `tools/rf/run_status.py`.
const List<String> runStatusKeys = <String>[
  'state',
  'page',
  'scan',
  'link',
  'linkEnd',
  'gatt',
  'notify',
  'scanTotal',
  'notifyTotal',
  'notifyMode',
  'gattRead',
  'gattReads',
  'scanTimeout',
  'scanFilter',
  'gattTarget',
  'gattMatch',
  'gattProps',
  'gattReadTotal',
  'mtu',
  'mtuWrites',
  'mtuQueryTotal',
  'mtuRequest',
  'phy',
  'phyValue',
  'phyQueryTotal',
  'phyRequest',
  'priority',
  'refresh',
  'descriptor',
  'descriptorValue',
  'descriptorWrite',
  'descriptorReadTotal',
  'devices',
  'devicesCount',
  'devicesPeer',
  'devicesKind',
  'platformAdopt',
  'platformAdoptMatches',
  'adopt',
  'auto',
  'bond',
  'failure',
];

const String runStatusNone = 'none';
const String runStatusUnknown = 'unknown';

final RegExp _platformIdentityRe = RegExp(r'\[([^/\]\s:]+)/([^\]\s:]+)(?:[^\]]*)\]$');
final RegExp _domainIdentityRe = RegExp(r'^([a-z]+)/([a-z0-9_.]+)');

String failureIdentity(String text) {
  final trimmed = text.trim();
  if (trimmed.isEmpty) return runStatusNone;
  final platform = _platformIdentityRe.firstMatch(trimmed);
  if (platform != null && platform.group(1) != null && platform.group(2) != null) {
    return '${platform.group(1)!.toLowerCase()}/${platform.group(2)!}';
  }
  final domain = _domainIdentityRe.firstMatch(trimmed);
  if (domain != null && domain.group(1) != null && domain.group(2) != null) {
    return '${domain.group(1)!}/${domain.group(2)!}';
  }
  return runStatusUnknown;
}

String _sanitizeField(String value) =>
    value.replaceAll(RegExp(r'[;\r\n]+'), ' ').trim();

String encodeRunStatus(Map<String, Object> facts) {
  return runStatusKeys
      .map((key) => '$key=${_sanitizeField((facts[key] ?? runStatusNone).toString())}')
      .join(';');
}

Map<String, String> parseStatusMap(String raw) {
  final map = <String, String>{};
  for (final token in raw.split(';')) {
    final trimmed = token.trim();
    final eq = trimmed.indexOf('=');
    if (eq > 0) {
      map[trimmed.substring(0, eq)] = trimmed.substring(eq + 1);
    }
  }
  return map;
}
