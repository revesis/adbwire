#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/.."
source scripts/env.sh
cd app
flutter pub get
dart run pigeon --input pigeons/discovery.dart
# Pigeon output does not necessarily match the SDK formatter.
dart format lib/discovery.g.dart
dart format --output=none --set-exit-if-changed lib/*.dart test pigeons
flutter analyze --no-pub
flutter test --no-pub
