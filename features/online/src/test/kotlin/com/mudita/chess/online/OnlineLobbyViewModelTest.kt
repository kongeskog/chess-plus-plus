package com.mudita.chess.online

import com.google.common.truth.Truth.assertThat
import com.mudita.chess.coroutines.Dispatchers
import com.mudita.chess.coroutines.MainDispatcherExtension
import com.mudita.chess.p2p.MatchKeepAlive
import com.mudita.chess.p2p.OnlineColorPref
import com.mudita.chess.p2p.OnlineLobbyState
import com.mudita.chess.p2p.OnlineMatchManager
import com.mudita.chess.p2p.OnlinePreferencesStore
import com.mudita.chess.p2p.P2pTransport
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.extension.ExtendWith

@ExtendWith(MainDispatcherExtension::class)
class OnlineLobbyViewModelTest {

    private class FakePrefs : OnlinePreferencesStore {
        private var name = "Player"
        override fun getPlayerName(): String = name
        override fun setPlayerName(name: String) { this.name = name }
    }

    private class FakeKeepAlive : MatchKeepAlive {
        override fun start() = Unit
        override fun stop() = Unit
        override fun registerNetworkCallback(onChanged: () -> Unit) = Unit
        override fun unregisterNetworkCallback() = Unit
    }

    private class FakeTransport : P2pTransport {
        override val isAvailable: Boolean = true
        var lastHostedColor: String? = null
        var quickMatchStarted = false
        var quickMatchClock: Triple<Boolean, Int, Int>? = null
        var lastJoinedTarget: String? = null

        override fun init(keyDir: String): String = "f".repeat(64)
        override fun generateRoomCode(): String = "K7M4P2"
        override fun hostRoom(
            code: String,
            playerName: String,
            colorPref: String,
            clockOn: Boolean,
            clockMinutes: Int,
            clockIncrementSec: Int
        ): String {
            lastHostedColor = colorPref
            return "OK"
        }

        override fun joinRoom(target: String, playerName: String): String {
            lastJoinedTarget = target
            return "OK"
        }

        override fun quickMatch(
            playerName: String,
            clockOn: Boolean,
            clockMinutes: Int,
            clockIncrementSec: Int
        ): String {
            quickMatchStarted = true
            quickMatchClock = Triple(clockOn, clockMinutes, clockIncrementSec)
            return "OK"
        }

        override fun sendJson(json: String): String = "OK"
        override fun pollEvent(timeoutMs: Int): String = ""
        override fun disconnect() = Unit
        override fun networkChange() = Unit
    }

    @Test
    fun `validates join code and starts host and quick match flows`() {
        val transport = FakeTransport()
        val manager = OnlineMatchManager(
            keyDirProvider = { "/tmp/test" },
            dispatchers = Dispatchers(),
            prefsStore = FakePrefs(),
            keepAlive = FakeKeepAlive(),
            transport = transport
        )
        val vm = OnlineLobbyViewModel(manager)

        assertThat(vm.state.localEndpointId).isEqualTo("f".repeat(64))

        vm.handleUiEvent(OnlineLobbyUiEvent.OpenJoinInputClicked)
        vm.handleUiEvent(OnlineLobbyUiEvent.JoinCodeChanged("BAD"))
        vm.handleUiEvent(OnlineLobbyUiEvent.ConfirmJoinClicked)
        assertThat(vm.state.inputError).isNotNull()
        assertThat(transport.lastJoinedTarget).isNull()

        vm.handleUiEvent(OnlineLobbyUiEvent.JoinCodeChanged("K7M-4P2"))
        vm.handleUiEvent(OnlineLobbyUiEvent.ConfirmJoinClicked)
        assertThat(vm.state.inputError).isNull()
        assertThat(transport.lastJoinedTarget).isEqualTo("K7M-4P2")

        vm.handleUiEvent(OnlineLobbyUiEvent.CancelActiveSessionClicked)
        assertThat(vm.state.lobbyState).isEqualTo(OnlineLobbyState.Idle)

        vm.handleUiEvent(OnlineLobbyUiEvent.OpenCreateConfigClicked)
        vm.handleUiEvent(OnlineLobbyUiEvent.ColorPrefSelected(OnlineColorPref.WHITE))
        vm.handleUiEvent(OnlineLobbyUiEvent.StartCreateRoomClicked)
        assertThat(transport.lastHostedColor).isEqualTo("white")

        vm.handleUiEvent(OnlineLobbyUiEvent.CancelActiveSessionClicked)
        vm.handleUiEvent(OnlineLobbyUiEvent.QuickMatchClicked)
        assertThat(transport.quickMatchStarted).isTrue()
        assertThat(transport.quickMatchClock).isEqualTo(Triple(true, 3, 0))
    }
}
