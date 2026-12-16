// Copyright 2012 The Chromium Authors
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
// Mock excerpt of upstream chrome/browser/prefs/browser_prefs.cc.

#include "chrome/browser/prefs/browser_prefs.h"

#include "chrome/browser/metrics/chrome_metrics_service_client.h"
#include "components/prefs/pref_registry_simple.h"

void RegisterLocalState(PrefRegistrySimple* registry) {
  // Call outs to individual subsystems that register Local State (browser-wide)
  // prefs en masse. See RegisterProfilePrefs for per-profile prefs. Please
  // keep this list alphabetized.
  ChromeMetricsServiceClient::RegisterPrefs(registry);
}

void RegisterProfilePrefs(user_prefs::PrefRegistrySyncable* registry,
                          const std::string& locale) {
  // Please keep this list alphabetized.
}
