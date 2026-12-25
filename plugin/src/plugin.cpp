/**
 * @file plugin.cpp
 *
 * An SCS telemetry plugin whose entire job is to report the state of the
 * indicators. The game loads it, it watches five channels, and it pushes a
 * twelve-byte datagram at loopback whenever something changes.
 *
 * It is deliberately incurious about everything else. Anything this file does
 * happens inside the game's own frame loop, so the only acceptable amount of
 * work is almost none: no allocation, no logging in the hot path, and a socket
 * that can never block. A plugin that stutters the game is worse than no
 * plugin.
 */

#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <chrono>

#include "scssdk_telemetry.h"
#include "eurotrucks2/scssdk_eut2.h"
#include "eurotrucks2/scssdk_telemetry_eut2.h"
#include "amtrucks/scssdk_ats.h"
#include "amtrucks/scssdk_telemetry_ats.h"
#include "etm_wire.h"

#ifdef _WIN32
#  include <winsock2.h>
#  include <ws2tcpip.h>
   typedef SOCKET etm_socket_t;
#  define ETM_INVALID_SOCKET INVALID_SOCKET
#else
#  include <sys/socket.h>
#  include <netinet/in.h>
#  include <arpa/inet.h>
#  include <unistd.h>
#  include <fcntl.h>
#  include <stdlib.h>
   typedef int etm_socket_t;
#  define ETM_INVALID_SOCKET (-1)
#endif

#ifdef _WIN32
// Without dllexport the DLL exports nothing and the game passes over it in
// silence -- the same failure the Linux build hits via -fvisibility=hidden.
#define ETM_EXPORT __declspec(dllexport)
#else
#define ETM_EXPORT __attribute__((visibility("default")))
#endif

namespace {

/**
 * The live state, assembled from channel callbacks and sent at frame end.
 *
 * Each `uint8_t` is written by exactly one channel callback and read only by
 * the frame-end callback, all on the game's telemetry thread, so no
 * synchronisation is needed.
 */
struct state_t {
	uint8_t left_on;
	uint8_t right_on;
	uint8_t left_lamp;
	uint8_t right_lamp;
	uint8_t electric;
	uint8_t paused;
};

state_t state;

etm_socket_t sock = ETM_INVALID_SOCKET;
sockaddr_in destination;
uint32_t sequence;

/** Last flags actually transmitted, to suppress unchanged packets. */
uint8_t last_sent_flags;
bool ever_sent;

std::chrono::steady_clock::time_point last_send_time;

/**
 * How often to repeat an unchanged state.
 *
 * The daemon needs to distinguish "indicators are off" from "the game went
 * away", because those call for different behaviour: the first restores the
 * resting colour, the second should too, but only the heartbeat can prove the
 * difference rather than assuming it. Repeating four times a second is far
 * below anything that matters for cost and well inside any sensible timeout.
 */
const auto heartbeat_interval = std::chrono::milliseconds(250);

scs_log_t game_log;

/** Store a bool channel into the byte pointed at by the registration context. */
SCSAPI_VOID store_bool(const scs_string_t /*name*/, const scs_u32_t /*index*/,
                       const scs_value_t *const value, const scs_context_t context)
{
	if (!context) {
		return;
	}
	// A channel can legitimately report a type we did not ask for if the API
	// version changes under us; treating that as "false" is safer than
	// reinterpreting the union.
	const bool on = value
	    && value->type == SCS_VALUE_TYPE_bool
	    && value->value_bool.value;
	*static_cast<uint8_t *>(context) = on ? 1u : 0u;
}

uint8_t current_flags()
{
	uint8_t flags = 0;
	if (state.left_on)   flags |= ETM_FLAG_LEFT_ON;
	if (state.right_on)  flags |= ETM_FLAG_RIGHT_ON;
	if (state.left_lamp) flags |= ETM_FLAG_LEFT_LAMP;
	if (state.right_lamp)flags |= ETM_FLAG_RIGHT_LAMP;
	if (state.electric)  flags |= ETM_FLAG_ELECTRIC;
	if (state.paused)    flags |= ETM_FLAG_PAUSED;
	return flags;
}

void send_state(uint8_t flags)
{
	if (sock == ETM_INVALID_SOCKET) {
		return;
	}

	etm_wire_packet_t packet;
	memset(&packet, 0, sizeof(packet));
	packet.magic = ETM_WIRE_MAGIC;
	packet.sequence = ++sequence;
	packet.version = ETM_WIRE_VERSION;
	packet.flags = flags;

	// Fire and forget. The socket is non-blocking and we ignore the result
	// entirely: if nothing is listening, the ICMP rejection surfaces here as
	// an error we have no use for, and retrying inside the game loop is the
	// last thing we want. The next frame will carry the state again.
	sendto(sock, reinterpret_cast<const char *>(&packet), sizeof(packet), 0,
	       reinterpret_cast<const sockaddr *>(&destination), sizeof(destination));

	last_sent_flags = flags;
	ever_sent = true;
	last_send_time = std::chrono::steady_clock::now();
}

SCSAPI_VOID frame_end(const scs_event_t /*event*/, const void *const /*event_info*/,
                      const scs_context_t /*context*/)
{
	const uint8_t flags = current_flags();
	const auto now = std::chrono::steady_clock::now();

	// Send on any change at once -- the whole point is that the LED tracks the
	// lamp phase tightly -- and otherwise only often enough to prove we are
	// still here.
	const bool changed = !ever_sent || flags != last_sent_flags;
	const bool due = (now - last_send_time) >= heartbeat_interval;

	if (changed || due) {
		send_state(flags);
	}
}

SCSAPI_VOID on_pause(const scs_event_t event, const void *const /*event_info*/,
                     const scs_context_t /*context*/)
{
	state.paused = (event == SCS_TELEMETRY_EVENT_paused) ? 1u : 0u;

	// While paused the game stops delivering frame_end, so the heartbeat would
	// stall and the daemon would conclude the game had exited. Send the
	// transition explicitly so it learns the real reason the stream stopped.
	send_state(current_flags());
}

bool open_socket()
{
#ifdef _WIN32
	WSADATA wsa;
	if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0) {
		return false;
	}
#endif

	sock = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
	if (sock == ETM_INVALID_SOCKET) {
		return false;
	}

	// Non-blocking, so a full send buffer costs us a dropped packet rather
	// than a stalled frame.
#ifdef _WIN32
	u_long non_blocking = 1;
	ioctlsocket(sock, FIONBIO, &non_blocking);
#else
	const int flags = fcntl(sock, F_GETFL, 0);
	if (flags >= 0) {
		fcntl(sock, F_SETFL, flags | O_NONBLOCK);
	}
#endif

	unsigned short port = ETM_WIRE_PORT;
	if (const char *override_port = getenv("ETM_PORT")) {
		const int parsed = atoi(override_port);
		if (parsed > 0 && parsed <= 65535) {
			port = static_cast<unsigned short>(parsed);
		}
	}

	memset(&destination, 0, sizeof(destination));
	destination.sin_family = AF_INET;
	destination.sin_port = htons(port);
	destination.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
	return true;
}

} // namespace

/**
 * Plugin entry point. See scssdk_telemetry.h.
 */
ETM_EXPORT SCSAPI_RESULT scs_telemetry_init(const scs_u32_t version,
                                            const scs_telemetry_init_params_t *const params)
{
	// We only know how to speak 1.01. Refusing an unknown version is safer
	// than guessing at a layout we were not compiled against.
	if (version != SCS_TELEMETRY_VERSION_1_01) {
		return SCS_RESULT_unsupported;
	}

	const scs_telemetry_init_params_v101_t *const p =
	    static_cast<const scs_telemetry_init_params_v101_t *>(params);

	game_log = p->common.log;
	memset(&state, 0, sizeof(state));
	sequence = 0;
	last_sent_flags = 0;
	ever_sent = false;
	last_send_time = std::chrono::steady_clock::now();

	if (!open_socket()) {
		game_log(SCS_LOG_TYPE_error, "ets-to-moza: could not open the loopback socket");
		return SCS_RESULT_generic_error;
	}

	const bool events_ok =
	    (p->register_for_event(SCS_TELEMETRY_EVENT_frame_end, frame_end, NULL) == SCS_RESULT_ok) &&
	    (p->register_for_event(SCS_TELEMETRY_EVENT_paused, on_pause, NULL) == SCS_RESULT_ok) &&
	    (p->register_for_event(SCS_TELEMETRY_EVENT_started, on_pause, NULL) == SCS_RESULT_ok);

	if (!events_ok) {
		game_log(SCS_LOG_TYPE_error, "ets-to-moza: event registration failed");
		return SCS_RESULT_generic_error;
	}

	// The logical stalk state and the lamp phase are different channels and we
	// want both: see the flag documentation in etm_wire.h for why.
	p->register_for_channel(SCS_TELEMETRY_TRUCK_CHANNEL_lblinker, SCS_U32_NIL,
	                        SCS_VALUE_TYPE_bool, SCS_TELEMETRY_CHANNEL_FLAG_none,
	                        store_bool, &state.left_on);
	p->register_for_channel(SCS_TELEMETRY_TRUCK_CHANNEL_rblinker, SCS_U32_NIL,
	                        SCS_VALUE_TYPE_bool, SCS_TELEMETRY_CHANNEL_FLAG_none,
	                        store_bool, &state.right_on);
	p->register_for_channel(SCS_TELEMETRY_TRUCK_CHANNEL_light_lblinker, SCS_U32_NIL,
	                        SCS_VALUE_TYPE_bool, SCS_TELEMETRY_CHANNEL_FLAG_none,
	                        store_bool, &state.left_lamp);
	p->register_for_channel(SCS_TELEMETRY_TRUCK_CHANNEL_light_rblinker, SCS_U32_NIL,
	                        SCS_VALUE_TYPE_bool, SCS_TELEMETRY_CHANNEL_FLAG_none,
	                        store_bool, &state.right_lamp);
	p->register_for_channel(SCS_TELEMETRY_TRUCK_CHANNEL_electric_enabled, SCS_U32_NIL,
	                        SCS_VALUE_TYPE_bool, SCS_TELEMETRY_CHANNEL_FLAG_none,
	                        store_bool, &state.electric);

	game_log(SCS_LOG_TYPE_message, "ets-to-moza: indicator telemetry active");
	return SCS_RESULT_ok;
}

/**
 * Plugin teardown. See scssdk_telemetry.h.
 *
 * Channel and event registrations are removed by the game, so only the socket
 * is ours to close.
 */
ETM_EXPORT SCSAPI_VOID scs_telemetry_shutdown(void)
{
	if (sock != ETM_INVALID_SOCKET) {
		// Tell the daemon we are going rather than leaving it to time out, so
		// the LED returns to its resting colour the moment the game quits.
		state.left_on = state.right_on = 0;
		state.left_lamp = state.right_lamp = 0;
		state.electric = 0;
		send_state(current_flags());

#ifdef _WIN32
		closesocket(sock);
		WSACleanup();
#else
		close(sock);
#endif
		sock = ETM_INVALID_SOCKET;
	}
	game_log = NULL;
}
