/**
 * @file etm_wire.h
 *
 * The packet the in-game plugin sends to the ets-to-moza daemon.
 *
 * This is a UDP datagram to loopback rather than shared memory, and that is a
 * deliberate choice: on Linux the game is very often the Windows depot running
 * under Proton, and a Wine process cannot hand a shared-memory region to a
 * native Linux process. A loopback socket crosses that boundary without
 * caring which side of it either end lives on. It also means the daemon can be
 * started and stopped freely while the game runs.
 *
 * One datagram is one complete state. There is no fragmentation to reassemble
 * and no partial read to guard against, so the reader needs no sequence lock —
 * it either gets a whole packet or none. `sequence` exists only so a reader
 * can discard a datagram that arrived out of order, which UDP permits even on
 * loopback.
 *
 * Layout rules, because two languages have to agree: fixed-width types only,
 * explicit little-endian, and no bitfields or bools.
 */
#ifndef ETM_WIRE_H
#define ETM_WIRE_H

#include <stdint.h>

/** "ETM1" little-endian. Distinguishes our datagram from anything else. */
#define ETM_WIRE_MAGIC 0x314D5445u

/** Bump on any layout change. The reader refuses anything it does not know. */
#define ETM_WIRE_VERSION 1u

/** Default loopback port. Both ends allow this to be overridden. */
#define ETM_WIRE_PORT 27650

/**
 * @name State flags
 *
 * The distinction between the two pairs matters, and it is the whole reason
 * this app can look right rather than approximately right.
 *
 * The `_ON` flags are the logical state of the stalk: true for as long as the
 * indicator is engaged, regardless of the lamp's flash phase. The `_LAMP`
 * flags are whether the bulb is lit *at this instant*, which the game toggles
 * on its own cadence.
 *
 * Following `_LAMP` means the button LED flashes in exact lockstep with the
 * dashboard tell-tale, including the game's own timing and any mod that
 * changes it — rather than us running a free-wheeling timer that slowly drifts
 * out of phase with what the player sees on screen.
 */
//@{
#define ETM_FLAG_LEFT_ON    (1u << 0)
#define ETM_FLAG_RIGHT_ON   (1u << 1)
#define ETM_FLAG_LEFT_LAMP  (1u << 2)
#define ETM_FLAG_RIGHT_LAMP (1u << 3)

/** Electrics on. With the key out there is no indicator to mirror. */
#define ETM_FLAG_ELECTRIC   (1u << 4)

/** Game paused. Telemetry freezes but stays valid. */
#define ETM_FLAG_PAUSED     (1u << 5)
//@}

#ifdef __cplusplus
extern "C" {
#endif

/**
 * One complete indicator state.
 *
 * Deliberately tiny. The plugin sends this from the telemetry frame callback,
 * which runs in the game's own loop, so the cost of producing it has to be
 * close to nothing: a non-blocking sendto of twelve bytes and no allocation.
 */
typedef struct {
	uint32_t magic;
	uint32_t sequence;
	uint8_t version;

	/** Bitwise OR of the ETM_FLAG_* values. */
	uint8_t flags;

	uint8_t reserved[2];
} etm_wire_packet_t;

/**
 * Lock the layout down. The Rust reader asserts the same number, so if either
 * side gains a field without the other, a build fails instead of the reader
 * silently misinterpreting every value after the change.
 */
#define ETM_WIRE_SIZE 12
#ifdef __cplusplus
static_assert(sizeof(etm_wire_packet_t) == ETM_WIRE_SIZE, "wire layout changed");
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(etm_wire_packet_t) == ETM_WIRE_SIZE, "wire layout changed");
#endif

#ifdef __cplusplus
}
#endif

#endif /* ETM_WIRE_H */
