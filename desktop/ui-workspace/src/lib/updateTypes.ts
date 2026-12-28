export interface AppUpdateCheckReport {
  current_build: number;
  latest_build: number;
  preview: boolean;
  current_version: string;
  latest_version: string;
  has_update: boolean;
  release_notes: string;
  published_at: string;
  release_url: string;
  asset_name: string;
  asset_url: string;
  asset_size_bytes: number;
  sha256_url: string;
  expected_sha256: string;
  can_in_app_install: boolean;
}

export interface AppUpdateDownloadStatus {
  revision: number;
  active: boolean;
  phase: string;
  version: string;
  build: number;
  asset_name: string;
  downloaded_bytes: number;
  total_bytes: number;
  percent: number;
  message: string;
  is_error: boolean;
}
