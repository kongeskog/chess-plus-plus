package com.mudita.chess.p2p

import com.google.common.truth.Truth.assertThat
import org.junit.jupiter.api.Test

class RoomCodeTest {

    @Test
    fun `generated code is 6 chars and valid`() {
        repeat(20) {
            val code = RoomCode.generate()
            assertThat(code).hasLength(6)
            assertThat(RoomCode.isValidCode(code)).isTrue()
            val formatted = RoomCode.format(code)
            assertThat(formatted).matches("[2-9A-Z]{3}-[2-9A-Z]{3}")
            assertThat(RoomCode.isValidJoinTarget(formatted)).isTrue()
            assertThat(RoomCode.isValidJoinTarget(formatted.lowercase())).isTrue()
        }
    }

    @Test
    fun `accepts 64 hex endpoint id and rejects garbage`() {
        val hexId = "0123456789abcdef".repeat(4)
        assertThat(RoomCode.isValidEndpointId(hexId)).isTrue()
        assertThat(RoomCode.isValidJoinTarget("iroh://$hexId")).isTrue()
        assertThat(RoomCode.isValidJoinTarget("abc")).isFalse()
        assertThat(RoomCode.isValidJoinTarget("000000")).isFalse()
    }
}
