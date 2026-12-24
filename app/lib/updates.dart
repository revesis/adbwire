import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

const _releasesApi =
    'https://api.github.com/repos/revesis/adbwire/releases?per_page=20';
const _maxAssetBytes = 256 * 1024 * 1024;
const _maxResponseBytes = 512 * 1024;

enum UpdateCheckStatus { available, upToDate, unavailable }

class ReleaseUpdate {
  const ReleaseUpdate({
    required this.tag,
    required this.assetName,
    required this.size,
    required this.sha256,
    this.notes,
  });

  final String tag;
  final String assetName;
  final int size;
  final String sha256;
  final String? notes;
}

class UpdateCheckResult {
  const UpdateCheckResult.available(ReleaseUpdate value)
    : status = UpdateCheckStatus.available,
      update = value,
      latestTag = null;

  const UpdateCheckResult.upToDate(this.latestTag)
    : status = UpdateCheckStatus.upToDate,
      update = null;

  const UpdateCheckResult.unavailable()
    : status = UpdateCheckStatus.unavailable,
      update = null,
      latestTag = null;

  final UpdateCheckStatus status;
  final ReleaseUpdate? update;
  final String? latestTag;
}

class ReleaseVersion implements Comparable<ReleaseVersion> {
  const ReleaseVersion(this.major, this.minor, this.patch);

  final int major;
  final int minor;
  final int patch;

  static final _pattern = RegExp(r'^[vV]?(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$');

  static ReleaseVersion? parse(String value) {
    final match = _pattern.firstMatch(value.trim());
    if (match == null) return null;
    final major = int.tryParse(match.group(1)!);
    final minor = int.tryParse(match.group(2)!);
    final patch = int.tryParse(match.group(3)!);
    if (major == null || minor == null || patch == null) return null;
    return ReleaseVersion(major, minor, patch);
  }

  @override
  int compareTo(ReleaseVersion other) {
    if (major != other.major) return major.compareTo(other.major);
    if (minor != other.minor) return minor.compareTo(other.minor);
    return patch.compareTo(other.patch);
  }
}

abstract class ReleaseFetcher {
  Future<String> fetch(Uri uri);
}

class GitHubReleaseFetcher implements ReleaseFetcher {
  static const _timeout = Duration(seconds: 15);
  static final _hostSuffix = '.githubusercontent.com';

  @override
  Future<String> fetch(Uri uri) async {
    if (uri.scheme != 'https' || uri.host != 'api.github.com') {
      throw const FormatException('Blocked release source');
    }
    final client = HttpClient()
      ..connectionTimeout = const Duration(seconds: 10);
    try {
      final request = await client.getUrl(uri).timeout(_timeout);
      request.followRedirects = true;
      request.maxRedirects = 5;
      request.headers.set(HttpHeaders.userAgentHeader, 'adbwire-updater');
      request.headers.set(
        HttpHeaders.acceptHeader,
        'application/vnd.github+json',
      );
      request.headers.set('X-GitHub-Api-Version', '2022-11-28');
      final response = await request.close().timeout(_timeout);
      for (final redirect in response.redirects) {
        _validateRedirect(redirect.location);
      }
      if (response.statusCode != 200) {
        await response.drain<void>();
        throw HttpException('GitHub release request failed', uri: uri);
      }
      final bytes = BytesBuilder(copy: false);
      var total = 0;
      await for (final chunk in response.timeout(_timeout)) {
        total += chunk.length;
        if (total > _maxResponseBytes) {
          throw const FormatException('Release response too large');
        }
        bytes.add(chunk);
      }
      return utf8.decode(bytes.takeBytes());
    } finally {
      client.close(force: true);
    }
  }

  static void _validateRedirect(Uri uri) {
    if (uri.scheme != 'https') {
      throw const FormatException('Blocked release redirect');
    }
    final host = uri.host;
    if (host != 'api.github.com' &&
        host != 'github.com' &&
        !host.endsWith(_hostSuffix)) {
      throw const FormatException('Blocked release redirect host');
    }
  }
}

class UpdateService {
  UpdateService({ReleaseFetcher? fetcher})
    : _fetcher = fetcher ?? GitHubReleaseFetcher();

  final ReleaseFetcher _fetcher;
  static final _api = Uri.parse(_releasesApi);
  static final _sha256Digest = RegExp(r'^sha256:([0-9a-fA-F]{64})$');
  static final _downloadPrefix =
      'https://github.com/revesis/adbwire/releases/download/';
  static const _assetNames = [
    'adbwire-android-arm64.apk',
    'adbwire-android-arm64-debug.apk',
  ];

  Future<UpdateCheckResult> check(String currentVersion) async {
    final current = ReleaseVersion.parse(currentVersion);
    if (current == null) return const UpdateCheckResult.unavailable();
    try {
      final body = await _fetcher.fetch(_api);
      final decoded = jsonDecode(body);
      if (decoded is! List) return const UpdateCheckResult.unavailable();
      final candidates = <({ReleaseVersion version, ReleaseUpdate update})>[];
      for (final item in decoded) {
        if (item is! Map) continue;
        if (item['draft'] == true) continue;
        final tag = item['tag_name'];
        if (tag is! String) continue;
        final version = ReleaseVersion.parse(tag);
        if (version == null) continue;
        final assets = item['assets'];
        if (assets is! List) continue;
        final update = _selectAsset(tag, assets, item['body']);
        if (update != null) candidates.add((version: version, update: update));
      }
      if (candidates.isEmpty) return const UpdateCheckResult.unavailable();
      candidates.sort((a, b) => b.version.compareTo(a.version));
      final best = candidates.first;
      if (best.version.compareTo(current) > 0) {
        return UpdateCheckResult.available(best.update);
      }
      return UpdateCheckResult.upToDate(best.update.tag);
    } catch (_) {
      return const UpdateCheckResult.unavailable();
    }
  }

  ReleaseUpdate? _selectAsset(String tag, List<dynamic> assets, Object? body) {
    for (final name in _assetNames) {
      for (final item in assets) {
        if (item is! Map || item['name'] != name) continue;
        if (item['state'] != null && item['state'] != 'uploaded') continue;
        final size = item['size'];
        if (size is! int || size <= 0 || size > _maxAssetBytes) continue;
        final digest = item['digest'];
        if (digest is! String) continue;
        final digestMatch = _sha256Digest.firstMatch(digest);
        if (digestMatch == null) continue;
        final url = item['browser_download_url'];
        if (url is! String || !url.startsWith(_downloadPrefix)) continue;
        final rawNotes = body is String ? body.trim() : '';
        final notes = rawNotes.isEmpty
            ? null
            : (rawNotes.length > 4000 ? rawNotes.substring(0, 4000) : rawNotes);
        return ReleaseUpdate(
          tag: tag,
          assetName: name,
          size: size,
          sha256: digestMatch.group(1)!.toLowerCase(),
          notes: notes,
        );
      }
    }
    return null;
  }
}
