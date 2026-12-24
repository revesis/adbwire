import 'package:adbwire/updates.dart';
import 'package:flutter_test/flutter_test.dart';

import 'update_fixtures.dart';

void main() {
  test('newest compatible GitHub release is offered with digest', () async {
    final fetcher = FakeReleaseFetcher(
      body: releasesJson([
        releaseFixture(tag: 'v0.0.2-dev', body: 'Highlights'),
        releaseFixture(tag: 'v0.0.1-dev'),
      ]),
    );
    final result = await UpdateService(fetcher: fetcher).check('0.0.1');
    expect(result.status, UpdateCheckStatus.available);
    expect(result.update!.tag, 'v0.0.2-dev');
    expect(result.update!.assetName, 'adbwire-android-arm64-debug.apk');
    expect(result.update!.size, 159118333);
    expect(result.update!.sha256, testSha256);
    expect(result.update!.notes, 'Highlights');
    expect(fetcher.calls, 1);
  });

  test('numeric version ordering is not lexical', () async {
    final fetcher = FakeReleaseFetcher(
      body: releasesJson([releaseFixture(tag: 'v0.0.10-dev')]),
    );
    final result = await UpdateService(fetcher: fetcher).check('0.0.2');
    expect(result.status, UpdateCheckStatus.available);
    expect(result.update!.tag, 'v0.0.10-dev');
  });

  test('same numeric core or older release is up to date', () async {
    final fetcher = FakeReleaseFetcher(
      body: releasesJson([releaseFixture(tag: 'v0.0.2-dev')]),
    );
    final service = UpdateService(fetcher: fetcher);
    for (final version in ['0.0.2', '0.0.10']) {
      final result = await service.check(version);
      expect(result.status, UpdateCheckStatus.upToDate, reason: version);
      expect(result.latestTag, 'v0.0.2-dev');
    }
  });

  test('draft and incompatible releases are skipped', () async {
    final fetcher = FakeReleaseFetcher(
      body: releasesJson([
        releaseFixture(tag: 'v0.0.4-dev', draft: true),
        releaseFixture(
          tag: 'v0.0.3-dev',
          assets: [
            {
              'name': 'adbwire-linux-x86_64',
              'size': 8000600,
              'state': 'uploaded',
              'digest': 'sha256:$testSha256',
              'browser_download_url': 'https://github.com/revesis/adbwire/releases/download/v0.0.3-dev/adbwire-linux-x86_64',
            },
          ],
        ),
        releaseFixture(tag: 'v0.0.2-dev'),
      ]),
    );
    final result = await UpdateService(fetcher: fetcher).check('0.0.1');
    expect(result.status, UpdateCheckStatus.available);
    expect(result.update!.tag, 'v0.0.2-dev');
  });

  test('missing or invalid asset metadata fails closed', () async {
    final cases = <List<Map<String, Object?>>>[
      [],
      [releaseFixture(tag: 'v0.0.2-dev', assets: [])],
      [
        releaseFixture(
          tag: 'v0.0.2-dev',
          assets: [
            assetFixture(
              'v0.0.2-dev',
              'adbwire-android-arm64-debug.apk',
              digest: null,
            ),
          ],
        ),
      ],
      [
        releaseFixture(
          tag: 'v0.0.2-dev',
          assets: [
            assetFixture(
              'v0.0.2-dev',
              'adbwire-android-arm64-debug.apk',
              digest: 'sha256:1234',
            ),
          ],
        ),
      ],
      [
        releaseFixture(
          tag: 'v0.0.2-dev',
          assets: [
            assetFixture(
              'v0.0.2-dev',
              'adbwire-android-arm64-debug.apk',
              url: 'https://example.invalid/update.apk',
            ),
          ],
        ),
      ],
      [
        releaseFixture(
          tag: 'v0.0.2-dev',
          assets: [
            assetFixture(
              'v0.0.2-dev',
              'adbwire-android-arm64-debug.apk',
              size: 512 * 1024 * 1024,
            ),
          ],
        ),
      ],
    ];
    for (final releases in cases) {
      final result = await UpdateService(
        fetcher: FakeReleaseFetcher(body: releasesJson(releases)),
      ).check('0.0.1');
      expect(result.status, UpdateCheckStatus.unavailable);
    }
  });

  test('network, JSON and installed version errors stay unavailable', () async {
    final failed = await UpdateService(
      fetcher: FakeReleaseFetcher(error: const FormatException('offline')),
    ).check('0.0.1');
    expect(failed.status, UpdateCheckStatus.unavailable);
    final malformed = await UpdateService(
      fetcher: FakeReleaseFetcher(body: 'not json'),
    ).check('0.0.1');
    expect(malformed.status, UpdateCheckStatus.unavailable);
    final notList = await UpdateService(fetcher: FakeReleaseFetcher(body: '{}'))
        .check('0.0.1');
    expect(notList.status, UpdateCheckStatus.unavailable);
    final fetcher = FakeReleaseFetcher(
      body: releasesJson([releaseFixture(tag: 'v0.0.2-dev')]),
    );
    expect(
      (await UpdateService(fetcher: fetcher).check('')).status,
      UpdateCheckStatus.unavailable,
    );
    expect(fetcher.calls, 0);
  });

  test('release version parser bounds accepted tags', () {
    expect(
      ReleaseVersion.parse('v0.0.2-dev')!
          .compareTo(const ReleaseVersion(0, 0, 2)),
      0,
    );
    expect(ReleaseVersion.parse('0.1.2+7')!.patch, 2);
    expect(ReleaseVersion.parse('v1.2'), isNull);
    expect(ReleaseVersion.parse('v1.2.x'), isNull);
  });
}
