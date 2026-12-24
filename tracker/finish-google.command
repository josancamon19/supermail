#!/bin/bash
# Publisher only. This helper never opens a browser, Mail or Keychain.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/google-cloud-sdk/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
export CLOUDSDK_CORE_DISABLE_PROMPTS=1
python3 tracker/deploy.py google
