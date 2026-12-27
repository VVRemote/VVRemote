/**
 * @file src/easytier/peer_pipe_config_ast.cpp
 * @brief Deterministic RFC 8259 JSON AST serializer for Route A+ `PeerPipeConfig` (< 155 lines).
 *
 * Serialization Contract:
 *  - Emits the typed `PeerPipeConfig` JSON schema consumed by Rust
 *    `easytier_pipe_validate_json()` and `easytier_pipe_start_json()`.
 *  - Deterministic field ordering guarantees stable 64-bit FNV-1a digests in
 *    `EasyTierHostRuntime::apply_or_reload()`, preventing unnecessary P2P tunnel
 *    teardowns when unrelated host settings are saved in the Web UI.
 */
#include "peer_pipe_config_ast.h"

#include <array>
#include <ostream>
#include <sstream>
#include <utility>

#if __has_include(<nlohmann/json.hpp>)
  #include <nlohmann/json.hpp>
  #define VIBE_HAS_NLOHMANN_JSON 1
#endif

namespace vibe::easytier {

#if !defined(VIBE_HAS_NLOHMANN_JSON)
  namespace {

    void write_escaped_quoted_string(std::ostream &os, std::string_view s) {
      os.put('"');
      for (unsigned char ch : s) {
        switch (ch) {
          case '\b':
            os.write("\\b", 2);
            break;
          case '\t':
            os.write("\\t", 2);
            break;
          case '\n':
            os.write("\\n", 2);
            break;
          case '\f':
            os.write("\\f", 2);
            break;
          case '\r':
            os.write("\\r", 2);
            break;
          case '"':
            os.write("\\\"", 2);
            break;
          case '\\':
            os.write("\\\\", 2);
            break;
          default:
            if (ch < 0x20 || ch == 0x7F) {
              std::array<char, 6> seq {'\\', 'u', '0', '0', '0', '0'};
              constexpr char kHex[] = "0123456789abcdef";
              seq[4] = kHex[(ch >> 4) & 0x0F];
              seq[5] = kHex[ch & 0x0F];
              os.write(seq.data(), static_cast<std::streamsize>(seq.size()));
            } else {
              os.put(static_cast<char>(ch));
            }
            break;
        }
      }
      os.put('"');
    }

    /// Minimal typed JSON AST builder used only when `<nlohmann/json.hpp>` is absent in isolated unit tests.
    class JsonAstObject {
    public:
      struct Value {
        enum class Kind {
          Bool,
          Uint,
          Str,
          Arr
        };
        Kind kind = Kind::Bool;
        bool b = false;
        uint64_t u = 0;
        std::string s {};
        std::vector<std::string> arr {};
      };

      void set_bool(std::string key, bool val) {
        fields_.emplace_back(std::move(key), Value {Value::Kind::Bool, val, 0, {}, {}});
      }

      void set_uint(std::string key, uint64_t val) {
        fields_.emplace_back(std::move(key), Value {Value::Kind::Uint, false, val, {}, {}});
      }

      void set_string(std::string key, std::string val) {
        fields_.emplace_back(std::move(key), Value {Value::Kind::Str, false, 0, std::move(val), {}});
      }

      void set_string_array(std::string key, std::vector<std::string> vals) {
        fields_.emplace_back(std::move(key), Value {Value::Kind::Arr, false, 0, {}, std::move(vals)});
      }

      std::string dump() const {
        std::ostringstream os;
        os.put('{');
        for (std::size_t i = 0; i < fields_.size(); ++i) {
          if (i > 0) {
            os.put(',');
          }
          write_escaped_quoted_string(os, fields_[i].first);
          os.put(':');
          const Value &v = fields_[i].second;
          switch (v.kind) {
            case Value::Kind::Bool:
              os << (v.b ? "true" : "false");
              break;
            case Value::Kind::Uint:
              os << v.u;
              break;
            case Value::Kind::Str:
              write_escaped_quoted_string(os, v.s);
              break;
            case Value::Kind::Arr:
              os.put('[');
              for (std::size_t j = 0; j < v.arr.size(); ++j) {
                if (j > 0) {
                  os.put(',');
                }
                write_escaped_quoted_string(os, v.arr[j]);
              }
              os.put(']');
              break;
          }
        }
        os.put('}');
        return os.str();
      }

    private:
      std::vector<std::pair<std::string, Value>> fields_;
    };

  }  // namespace
#endif

  std::string serialize_peer_pipe_config_json(const PeerPipeConfig &spec) {
#if defined(VIBE_HAS_NLOHMANN_JSON)
    const nlohmann::json payload = {
      {"instance_name", spec.instance_name},
      {"hostname", spec.hostname},
      {"network_name", spec.network_name},
      {"network_secret", spec.network_secret},
      {"bootstrap_peers", spec.bootstrap_peers},
      {"relay_peers", spec.relay_peers},
      {"listen_port", spec.listen_port},
      {"enable_ipv6", spec.enable_ipv6},
      {"enable_upnp", spec.enable_upnp},
      {"need_p2p", spec.need_p2p},
      {"sym_hole_punching", spec.sym_hole_punching},
      {"latency_first", spec.latency_first},
      {"strict_p2p_only", spec.strict_p2p_only},
    };
    return payload.dump();
#else
    JsonAstObject ast;
    ast.set_string("instance_name", spec.instance_name);
    ast.set_string("hostname", spec.hostname);
    ast.set_string("network_name", spec.network_name);
    ast.set_string("network_secret", spec.network_secret);
    ast.set_string_array("bootstrap_peers", spec.bootstrap_peers);
    ast.set_string_array("relay_peers", spec.relay_peers);
    ast.set_uint("listen_port", spec.listen_port);
    ast.set_bool("enable_ipv6", spec.enable_ipv6);
    ast.set_bool("enable_upnp", spec.enable_upnp);
    ast.set_bool("need_p2p", spec.need_p2p);
    ast.set_bool("sym_hole_punching", spec.sym_hole_punching);
    ast.set_bool("latency_first", spec.latency_first);
    ast.set_bool("strict_p2p_only", spec.strict_p2p_only);
    return ast.dump();
#endif
  }

}  // namespace vibe::easytier
