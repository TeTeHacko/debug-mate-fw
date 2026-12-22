#include "dap_packet.h"
#include <stdbool.h>

#include <DAP_config.h>
#include "DAP.h"

#if DAP_JTAG || SWO_UART || SWO_MANCHESTER || DAP_UART
#error "Update packet validation before enabling more CMSIS-DAP transports"
#endif

/* Request bytes consumed and maximum reply length, including the command byte. Unknown
 * commands (and the empty vendor hooks) consume one byte and return a one-byte reply. */
static size_t command_size(const uint8_t *req, size_t len, size_t *reply)
{
    size_t used = 1;
    *reply = 2;
    switch (req[0]) {
    case ID_DAP_Info: {
        if (len < 2) {
            return 0;
        }
        /* Info has no side effects; use its actual length for batches of queries. */
        uint8_t info[2 + UINT8_MAX];
        *reply = DAP_ProcessCommand(req, info) & 0xFFFFU;
        used = 2;
        break;
    }
    case ID_DAP_Connect:
    case ID_DAP_SWD_Configure:
    case ID_DAP_JTAG_IDCODE:
        used = 2;
        break;
    case ID_DAP_HostStatus:
    case ID_DAP_Delay:
        used = 3;
        break;
    case ID_DAP_ResetTarget:
        *reply = 3;
        break;
    case ID_DAP_Disconnect:
        break;
    case ID_DAP_SWJ_Pins:
        used = 7;
        break;
    case ID_DAP_SWJ_Clock:
        used = 5;
        break;
    case ID_DAP_SWJ_Sequence:
    case ID_DAP_JTAG_Configure:
        if (len < 2) {
            return 0;
        }
        used = 2 + (req[0] == ID_DAP_SWJ_Sequence ? ((req[1] ? req[1] : 256U) + 7U) / 8U : req[1]);
        break;
    case ID_DAP_SWD_Sequence:
    case ID_DAP_JTAG_Sequence:
        if (len < 2) {
            return 0;
        }
        used = 2;
        for (unsigned i = 0; i < req[1]; ++i) {
            if (used >= len) {
                return 0;
            }
            uint8_t info = req[used++];
            unsigned clocks = info & SWD_SEQUENCE_CLK;
            unsigned bytes = ((clocks ? clocks : 64U) + 7U) / 8U;
            if (req[0] == ID_DAP_SWD_Sequence && (info & SWD_SEQUENCE_DIN)) {
                *reply += bytes;
            } else {
                used += bytes;
            }
        }
        break;
    case ID_DAP_TransferConfigure:
    case ID_DAP_WriteABORT:
        used = 6;
        break;
    case ID_DAP_Transfer:
        if (len < 3) {
            return 0;
        }
        used = 3;
        *reply = 3;
        for (unsigned i = 0; i < req[2]; ++i) {
            if (used >= len) {
                return 0;
            }
            uint8_t flags = req[used++];
            if ((flags & DAP_TRANSFER_RnW) && !(flags & DAP_TRANSFER_MATCH_VALUE)) {
                *reply += 4;
            } else {
                used += 4;
            }
            if (TIMESTAMP_CLOCK && (flags & DAP_TRANSFER_TIMESTAMP)) {
                *reply += 4; /* upper bound, including timestamps suppressed by the core */
            }
        }
        break;
    case ID_DAP_TransferBlock: {
        if (len < 5) {
            return 0;
        }
        size_t bytes = 4U * (req[2] | ((unsigned)req[3] << 8));
        used = 5;
        *reply = 4;
        if (req[4] & DAP_TRANSFER_RnW) {
            *reply += bytes;
        } else {
            used += bytes;
        }
        break;
    }
    default:
        *reply = 1;
        break;
    }
    return used <= len ? used : 0;
}

size_t dm_dap_packet(const uint8_t *req, size_t len, uint8_t *response)
{
    if (len && len <= DAP_PACKET_SIZE) {
        bool batch = req[0] == ID_DAP_ExecuteCommands;
        if (!batch || len >= 2) {
            size_t offset = batch ? 2 : 0;
            size_t room = DAP_PACKET_SIZE - offset;
            unsigned count = batch ? req[1] : 1;
            for (unsigned i = 0; i < count; ++i) {
                size_t max_reply;
                size_t used = offset < len ? command_size(req + offset, len - offset, &max_reply) : 0;
                if (!used || max_reply > room) {
                    response[0] = ID_DAP_Invalid;
                    return 1;
                }
                offset += used;
                room -= max_reply;
            }
            return DAP_ExecuteCommand(req, response) & 0xFFFFU;
        }
    }
    response[0] = ID_DAP_Invalid;
    return 1;
}
