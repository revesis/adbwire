import 'dart:convert';

import 'package:adbwire/updates.dart';

const testSha256 =
    'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa';

Map<String, Object?> assetFixture(
  String tag,
  String name, {
  int size = 159118333,
  String? digest = 'sha256:$testSha256',
  String? url,
}) => {
  'name': name,
  'size': size,
  'state': 'uploaded',
  'digest': digest,
  'browser_download_url':
      url ?? 'https://github.com/revesis/adbwire/releases/download/$tag/$name',
};

Map<String, Object?> releaseFixture({
  required String tag,
  bool draft = false,
  String? body,
  List<Map<String, Object?>>? assets,
}) => {
  'tag_name': tag,
  'draft': draft,
  'prerelease': true,
  'body': body ?? 'Release notes for $tag',
  'html_url': 'https://github.com/revesis/adbwire/releases/tag/$tag',
  'assets':
      assets ??
      [
        assetFixture(tag, 'adbwire-android-arm64-debug.apk'),
        {
          'name': 'adbwire-linux-x86_64',
          'size': 8000600,
          'state': 'uploaded',
          'digest': 'sha256:$testSha256',
          'browser_download_url':
              'https://github.com/revesis/adbwire/releases/download/$tag/adbwire-linux-x86_64',
        },
        assetFixture(tag, 'SHA256SUMS', size: 273),
      ],
};

String releasesJson(List<Map<String, Object?>> releases) =>
    jsonEncode(releases);

class FakeReleaseFetcher implements ReleaseFetcher {
  FakeReleaseFetcher({this.body, this.error});

  String? body;
  Object? error;
  int calls = 0;

  @override
  Future<String> fetch(Uri uri) async {
    calls++;
    if (error != null) throw error!;
    return body ?? '';
  }
}
