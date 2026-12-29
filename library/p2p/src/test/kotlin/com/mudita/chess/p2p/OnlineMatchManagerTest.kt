package com.mudita.chess.p2p

import com.google.common.truth.Truth.assertThat
import com.mudita.chess.coroutines.Dispatchers
import org.junit.jupiter.api.Test

class OnlineMatchManagerTest {

    private class FakePrefs : OnlinePreferencesStore {
        private var name = "Alice"
        override fun getPlayerName(): String = name
        override fun setPlayerName(name: String) {
            this.name = name
        }
    }

    private class FakeKeepAlive : MatchKeepAlive {
        var started = false
        override fun start() { started = true }
        override fun stop() { started = false }
        override fun registerNetworkCallback(onChanged: () -> Unit) = Unit
        override fun unregisterNetworkCallback() = Unit
    }

    private class FakeTransport : P2pTransport {
        override val isAvailable: Boolean = true
        val sentPayloads = mutableListOf<String>()
        var disconnected = false

        override fun init(keyDir: String): String = "a".repeat(64)
        override fun generateRoomCode(): String = "K7M4P2"
        override fun hostRoom(
            code: String,
            playerName: String,
            colorPref: String,
            clockOn: Boolean,
            clockMinutes: Int,
            clockIncrementSec: Int
        ): String = "OK"

        override fun joinRoom(target: String, playerName: String): String = "OK"
        override fun quickMatch(
            playerName: String,
            clockOn: Boolean,
            clockMinutes: Int,
            clockIncrementSec: Int
        ): String = "OK"

        override fun sendJson(json: String): String {
            sentPayloads += json
            return "OK"
        }

        override fun pollEvent(timeoutMs: Int): String = ""
        override fun disconnect() { disconnected = true }
        override fun networkChange() = Unit
    }

    @Test
    fun `handles matched and game events from native JSON`() {
        val transport = FakeTransport()
        val keepAlive = FakeKeepAlive()
        val manager = OnlineMatchManager(
            keyDirProvider = { "/tmp/test" },
            dispatchers = Dispatchers(),
            prefsStore = FakePrefs(),
            keepAlive = keepAlive,
            transport = transport
        )

        val init = manager.ensureInitialized()
        assertThat(init.isSuccess).isTrue()
        assertThat(manager.localEndpointId.value).isEqualTo("a".repeat(64))

        manager.handleRawEvent(
            """{"event":"room_ready","code":"K7M-4P2","endpoint_id":"${"b".repeat(64)}"}"""
        )
        assertThat(manager.lobbyState.value).isEqualTo(
            OnlineLobbyState.Hosting(code = "K7M-4P2", endpointId = "b".repeat(64), isReady = true)
        )

        manager.handleRawEvent(
            """{"event":"matched","game_id":"g1","local_side":"white","opponent_id":"${"c".repeat(64)}","opponent_name":"Bob","is_host":true,"clock_on":true,"clock_minutes":10,"clock_increment_sec":5}"""
        )
        val match = manager.activeMatch.value
        assertThat(match).isNotNull()
        assertThat(match?.localSideIsWhite).isTrue()
        assertThat(match?.opponentName).isEqualTo("Bob")
        assertThat(match?.clockOn).isTrue()
        assertThat(match?.clockMinutes).isEqualTo(10)
        assertThat(match?.clockIncrementSec).isEqualTo(5)

        assertThat(manager.sendMove(1, "e2e4", 600_000L, 600_000L)).isTrue()
        assertThat(transport.sentPayloads.single()).contains("\"type\":\"move\"")
        assertThat(transport.sentPayloads.single()).contains("\"lan\":\"e2e4\"")

        manager.handleRawEvent("""{"event":"presence","online":3,"searching":2}""")
        assertThat(manager.presence.value).isEqualTo(OnlinePresence(online = 3, searching = 2, isReady = true))

        manager.leaveMatch()
        assertThat(transport.disconnected).isTrue()
        assertThat(manager.activeMatch.value).isNull()
        assertThat(manager.lobbyState.value).isEqualTo(OnlineLobbyState.Idle)
    }
}
