"""Exercise config HTTPS dispatch and log reads without sockets or Steam."""
import argparse
import subprocess
import tempfile
from pathlib import Path


def fixture(root):
    source = (root / 'src/confighttp.cpp').read_text(encoding='utf-8')

    def registrar(name):
        begin = source.index(f'    auto {name} =')
        end = source.index('\n    };', begin) + len('\n    };')
        return source[begin:end]

    # Include both registration forms so a later duplicate cannot silently
    # overwrite the offloaded handler with a synchronous one.
    registrations = '\n'.join(line for line in source.splitlines()
                              if '("^/api/logs$"' in line or '("^/api/steam/' in line)
    return SUPPORT + registrar('register_api_route') + '\n' + registrar('register_io_route') + '\n' + registrations + CHECKS


SUPPORT = r'''
#include "src/config_http_log_read.h"
#include "src/single_flight.h"
#include <cassert>
#include <chrono>
#include <deque>
#include <functional>
#include <iostream>
#include <map>
#include <memory>
#include <sstream>
#include <thread>
using namespace std::chrono_literals;
namespace host_stream_control { using ticket_t = int; int request_ticket(){return 0;} }
struct Response { int code = 0; };
struct Request { bool authorized = true, csrf = true; };
using resp_https_t = std::shared_ptr<Response>;
using req_https_t = std::shared_ptr<Request>;
using Route = std::function<void(resp_https_t, req_https_t)>;
struct Shutdown { bool shutting_down = false; bool peek() const {return shutting_down;} };
namespace thread_pool_util {
  struct ThreadPool {
    std::deque<std::function<void()>> jobs;
    void push(std::function<void()> fn) {jobs.push_back(std::move(fn));}
    void drain() {
      while (!jobs.empty()) {
        auto job = std::move(jobs.front());
        jobs.pop_front();
        std::thread worker(std::move(job));
        worker.join();
      }
    }
  };
}
bool authenticate(resp_https_t response, req_https_t request) {
  if (!request->authorized) response->code = 401;
  return request->authorized;
}
int get_client_id(req_https_t) {return 1;}
bool validate_csrf_token(resp_https_t response, req_https_t request, int) {
  if (!request->csrf) response->code = 403;
  return request->csrf;
}
void gateway_timeout(resp_https_t response, const char *) {response->code = 504;}
void service_unavailable(resp_https_t response, const char *) {response->code = 503;}
void bad_request(resp_https_t response, req_https_t, const char *) {response->code = 400;}
const char *normalize_route_pattern(const char *pattern) {return pattern;}
unsigned registered = 0;
void record_token_route(const char *, const char *) {++registered;}
const auto io_thread = std::this_thread::get_id();
unsigned ran = 0;
void handle(resp_https_t response, req_https_t request) {
  assert(std::this_thread::get_id() != io_thread);
  if (!authenticate(response, request)) return;
  ++ran;
  response->code = 200;
}
void mutation(resp_https_t response, req_https_t request, const std::function<bool()> &cancelled) {
  assert(!cancelled());
  handle(response, request);
}
void routes() {
  auto shutdown_event = std::make_shared<Shutdown>();
  struct {
    std::map<std::string, std::map<std::string, Route>> resource;
    struct {int timeout_content = 1;} config;
  } server;
  thread_pool_util::ThreadPool steam_route_pool, log_route_pool;
  auto &getSteamStatus = handle, &getSteamGames = handle, &getLogs = handle;
  auto &postSteamLaunch = mutation, &postSteamForceSync = mutation;
'''

CHECKS = r'''
  assert(registered == 5);
  auto request = std::make_shared<Request>();
  auto call = [&](const char *path, const char *method) {
    auto response = std::make_shared<Response>();
    server.resource.at(path).at(method)(response, request);
    return response;
  };
  request->csrf = false;
  assert(call("^/api/steam/launch$", "POST")->code == 403);
  request->csrf = true;
  request->authorized = false;
  assert(call("^/api/logs$", "GET")->code == 401);
  assert(call("^/api/steam/force_sync$", "POST")->code == 401);
  assert(steam_route_pool.jobs.empty() && log_route_pool.jobs.empty());
  request->authorized = true;
  auto sync = call("^/api/steam/force_sync$", "POST");
  auto launch = call("^/api/steam/launch$", "POST");
  auto games = call("^/api/steam/games$", "GET");
  auto status = call("^/api/steam/status$", "GET");
  auto logs = call("^/api/logs$", "GET");
  assert(call("^/api/steam/launch$", "POST")->code == 503);
  assert(call("^/api/logs$", "GET")->code == 503);
  assert(steam_route_pool.jobs.size() == 4 && log_route_pool.jobs.size() == 1 && ran == 0);
  log_route_pool.drain();
  assert(logs->code == 200 && ran == 1 && !sync->code);
  request->authorized = false;
  steam_route_pool.drain();
  assert(status->code == 401 && games->code == 401 && sync->code == 401 && launch->code == 401 && ran == 1);
  request->authorized = true;
  auto expired = call("^/api/steam/launch$", "POST");
  std::this_thread::sleep_for(1050ms);
  steam_route_pool.drain();
  assert(expired->code == 504 && ran == 1);
  auto fresh = call("^/api/steam/launch$", "POST");
  steam_route_pool.drain();
  assert(fresh->code == 200 && ran == 2);
  auto stale = call("^/api/steam/force_sync$", "POST");
  shutdown_event->shutting_down = true;
  steam_route_pool.drain();
  assert(!stale->code && ran == 2);
  assert(call("^/api/logs$", "GET")->code == 503 && log_route_pool.jobs.empty());
}
void log_reads() {
  using confighttp::policy::read_log;
  for (const auto& [text, expected] : std::map<std::string, std::string>{
      {"", ""}, {"a\n", "a\n"}, {"a\nb\nc", "b\nc"}, {"a\nb\nc\n", "b\nc\n"},
      {"a\n\nc\n", "\nc\n"}, {"a\r\nb\r\nc\r\n", "b\r\nc\r\n"}}) {
    std::istringstream in(text);
    assert(read_log(in, 2, 1024).text == expected);
    assert(read_log(in, 0, 1024).text == text);
  }
  struct Meter : std::stringbuf {
    using std::stringbuf::stringbuf;
    std::streamsize read = 0;
    std::streamsize xsgetn(char *p, std::streamsize count) override {
      read += count;
      return std::stringbuf::xsgetn(p, count);
    }
  } meter(std::string(4 * 1024 * 1024, 'x') + "\nlast\n");
  std::istream in(&meter);
  assert(read_log(in, 1, 8 * 1024 * 1024).text == "last\n");
  assert(meter.read <= 32 * 1024 + 5);
  auto capped = read_log(in, 0, 64);
  assert(capped.truncated && capped.text == "last\n");
  std::istringstream crlf("first\r\nlast\r\n");
  assert(read_log(crlf, 0, 6, true).text == "last\n");
  assert(read_log(crlf, 1, 4096).text == "last\r\n");
  std::string long_line(65537, 'l');
  std::istringstream boundary("first\n" + long_line + "\nlast\n");
  assert(read_log(boundary, 2, 100000).text == long_line + "\nlast\n");
}
int main() {
  routes();
  log_reads();
  std::cout << "PASS: authenticated bounded dispatch, expiry, stop and log-tail reads\n";
}
'''


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--compiler', default='g++')
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[2]
    with tempfile.TemporaryDirectory() as folder:
        test = Path(folder) / 'config_http_io.cpp'
        test.write_text(fixture(repo), encoding='utf-8')
        exe = test.with_suffix('.exe')
        subprocess.run([args.compiler, '-std=c++23', '-Wall', '-Wextra', '-Werror', '-pthread',
                        '-I', str(repo), str(test), '-o', str(exe)], check=True)
        subprocess.run([str(exe)], check=True)
