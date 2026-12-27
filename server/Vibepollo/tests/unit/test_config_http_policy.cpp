#include <gtest/gtest.h>

#include <set>
#include <stdexcept>
#include <vector>

#include "src/config_http_policy.h"

namespace confighttp::policy {
  TEST(ConfigHttpPolicyTest, TokenRoutesExcludeAuthenticationEndpoints) {
    EXPECT_TRUE(is_token_route_eligible("/api/clients/list"));
    EXPECT_TRUE(is_token_route_eligible("/api/token/routes"));
    EXPECT_FALSE(is_token_route_eligible("/api/auth/login"));
    EXPECT_FALSE(is_token_route_eligible("/api/auth/sessions/abc123"));
    EXPECT_FALSE(is_token_route_eligible("/clients"));
  }

  TEST(ConfigHttpPolicyTest, CatalogMethodsUseThePreferredOrder) {
    std::set<std::string, std::less<>> methods {"PATCH", "DELETE", "POST", "GET", "TRACE"};
    EXPECT_EQ(ordered_methods_for_catalog(methods),
              (std::vector<std::string> {"GET", "POST", "PATCH", "DELETE", "TRACE"}));
  }

  TEST(ConfigHttpPolicyTest, TokenScopesRoundTripAndRejectUnknownValues) {
    EXPECT_EQ(scope_to_string(TokenScope::Read), "Read");
    EXPECT_EQ(scope_to_string(TokenScope::Write), "Write");
    EXPECT_EQ(scope_from_string("read"), TokenScope::Read);
    EXPECT_THROW(scope_from_string("admin"), std::invalid_argument);
    EXPECT_THROW(scope_to_string(static_cast<TokenScope>(-1)), std::invalid_argument);
  }

  TEST(ConfigHttpPolicyTest, UsesLocalhostForDualStackWildcard) {
    EXPECT_EQ(get_web_ui_host_for_local_open({}, false), "localhost");
    EXPECT_EQ(make_web_ui_url(get_web_ui_host_for_local_open({}, false), 47990),
              "https://localhost:47990");
  }

  TEST(ConfigHttpPolicyTest, UsesIpv4LoopbackForIpv4Wildcard) {
    EXPECT_EQ(get_web_ui_host_for_local_open({}, true), "127.0.0.1");
    EXPECT_EQ(get_web_ui_host_for_local_open("0.0.0.0", false), "127.0.0.1");
    EXPECT_EQ(make_web_ui_url(get_web_ui_host_for_local_open("0.0.0.0", false), 47990, "/login"),
              "https://127.0.0.1:47990/login");
  }

  TEST(ConfigHttpPolicyTest, UsesConfiguredIpv4AndIpv6Hosts) {
    EXPECT_EQ(get_web_ui_host_for_local_open("192.168.1.154", false), "192.168.1.154");
    EXPECT_EQ(get_web_ui_host_for_local_open("2001:db8::154", false), "[2001:db8::154]");
    EXPECT_EQ(make_web_ui_url("[2001:db8::154]", 47990, "/login"),
              "https://[2001:db8::154]:47990/login");
  }

  TEST(ConfigHttpPolicyTest, ResolvesRootVueV2RoutesAndPreservesApiTokens) {
    for (const auto path : {"/", "/settings", "/library", "/library/new", "/stats", "/stream", "/api-tokens"}) {
      const auto decision = resolve_web_ui_route(path);
      EXPECT_EQ(decision.action, WebUiRouteAction::ServeFile) << path;
      EXPECT_EQ(decision.target, "index.html") << path;
    }
  }

  TEST(ConfigHttpPolicyTest, RedirectsLegacyV2BookmarksToRootPaths) {
    const auto root_no_slash = resolve_web_ui_route("/v2");
    EXPECT_EQ(root_no_slash.action, WebUiRouteAction::RedirectFound);
    EXPECT_EQ(root_no_slash.target, "/");

    const auto root_slash = resolve_web_ui_route("/v2/");
    EXPECT_EQ(root_slash.action, WebUiRouteAction::RedirectFound);
    EXPECT_EQ(root_slash.target, "/");

    const auto settings = resolve_web_ui_route("/v2/settings");
    EXPECT_EQ(settings.action, WebUiRouteAction::RedirectFound);
    EXPECT_EQ(settings.target, "/settings");

    const auto settings_query = resolve_web_ui_route("/v2/settings", "category=display");
    EXPECT_EQ(settings_query.action, WebUiRouteAction::RedirectFound);
    EXPECT_EQ(settings_query.target, "/settings?category=display");

    const auto v2_missing_asset = resolve_web_ui_route("/v2/assets/missing.js");
    EXPECT_EQ(v2_missing_asset.action, WebUiRouteAction::NotFound);
  }

  TEST(ConfigHttpPolicyTest, RedirectsOnlyLocalBrowserBookmarks) {
    for (const auto path : {"/v2//other", "/v2/\\other", "/v2/api/auth/status", "/v2/covers", "/v2/line\nbreak"}) {
      EXPECT_EQ(resolve_web_ui_route(path).action, WebUiRouteAction::NotFound) << path;
    }
    EXPECT_EQ(resolve_web_ui_route("/v2/settings", "line\r\nbreak").action, WebUiRouteAction::NotFound);
    EXPECT_EQ(resolve_web_ui_route("/v2/api-tokens").target, "/api-tokens");
    EXPECT_EQ(resolve_web_ui_route("/clients", "sec=tokens").target, "/classic/clients?sec=tokens");
    EXPECT_EQ(resolve_web_ui_route("/applications/").target, "/classic/applications/");
    EXPECT_EQ(resolve_web_ui_route("/classic/api").action, WebUiRouteAction::NotFound);
  }

  TEST(ConfigHttpPolicyTest, ServesClassicFallbackRoutesAndRejectsMissingAssets) {
    for (const auto path : {"/classic", "/classic/", "/classic/settings", "/classic/applications", "/classic/webrtc"}) {
      const auto decision = resolve_web_ui_route(path);
      EXPECT_EQ(decision.action, WebUiRouteAction::ServeFile) << path;
      EXPECT_EQ(decision.target, "classic/index.html") << path;
    }

    for (const auto path : {"/classic/assets/missing.js", "/classic/images/missing.png", "/classic/file.txt"}) {
      const auto decision = resolve_web_ui_route(path);
      EXPECT_EQ(decision.action, WebUiRouteAction::NotFound) << path;
    }
  }

  TEST(ConfigHttpPolicyTest, RejectsReservedNamespacesAndMissingExtensionedFiles) {
    for (const auto path : {"/api", "/api/apps", "/assets", "/assets/missing.js", "/covers/1.png", "/images/missing.ico", "/missing.js"}) {
      const auto decision = resolve_web_ui_route(path);
      EXPECT_EQ(decision.action, WebUiRouteAction::NotFound) << path;
    }
  }
}  // namespace confighttp::policy
