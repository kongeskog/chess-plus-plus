package com.mudita.chess.online

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.navigation.navOptions
import com.mudita.chess.gameoptions.model.ClockChoices.INCREMENT_SECONDS
import com.mudita.chess.gameoptions.model.ClockChoices.MINUTES
import com.mudita.chess.gameoptions.model.ClockChoices.next
import com.mudita.chess.gameoptions.model.ClockChoices.previous
import com.mudita.chess.mvvm.StateHandler
import com.mudita.chess.navigation.NavAction.NavigateTo
import com.mudita.chess.navigation.NavAction.NavigateUp
import com.mudita.chess.navigation.NavActionsEmitter
import com.mudita.chess.navigation.routes.GameplayRoute
import com.mudita.chess.navigation.routes.MainRoute
import com.mudita.chess.p2p.OnlineColorPref
import com.mudita.chess.p2p.OnlineLobbyState
import com.mudita.chess.p2p.OnlineMatchManager
import com.mudita.chess.p2p.OnlinePresence
import com.mudita.chess.p2p.RoomCode
import kotlinx.coroutines.flow.launchIn
import kotlinx.coroutines.flow.onEach
import kotlinx.coroutines.launch

internal enum class OnlineSubScreen {
    MENU,
    CREATE_CONFIG,
    JOIN_INPUT
}

internal data class OnlineLobbyUiState(
    val subScreen: OnlineSubScreen = OnlineSubScreen.MENU,
    val playerName: String = "Player",
    val localEndpointId: String? = null,
    val isNativeAvailable: Boolean = true,
    val colorPref: OnlineColorPref = OnlineColorPref.RANDOM,
    val isClockOn: Boolean = false,
    val clockMinutes: Int = 10,
    val clockIncrementSeconds: Int = 0,
    val joinCodeInput: String = "",
    val inputError: String? = null,
    val lobbyState: OnlineLobbyState = OnlineLobbyState.Idle,
    val presence: OnlinePresence = OnlinePresence()
)

internal sealed interface OnlineLobbyUiEvent {
    data object BackClicked : OnlineLobbyUiEvent
    data class PlayerNameChanged(val value: String) : OnlineLobbyUiEvent
    data object QuickMatchClicked : OnlineLobbyUiEvent
    data object OpenCreateConfigClicked : OnlineLobbyUiEvent
    data object OpenJoinInputClicked : OnlineLobbyUiEvent
    data class ColorPrefSelected(val pref: OnlineColorPref) : OnlineLobbyUiEvent
    data object ClockSwitchToggled : OnlineLobbyUiEvent
    data object ClockMinusClicked : OnlineLobbyUiEvent
    data object ClockPlusClicked : OnlineLobbyUiEvent
    data object ClockIncrementMinusClicked : OnlineLobbyUiEvent
    data object ClockIncrementPlusClicked : OnlineLobbyUiEvent
    data object StartCreateRoomClicked : OnlineLobbyUiEvent
    data class JoinCodeChanged(val value: String) : OnlineLobbyUiEvent
    data object ConfirmJoinClicked : OnlineLobbyUiEvent
    data object CancelActiveSessionClicked : OnlineLobbyUiEvent
    data object DismissErrorClicked : OnlineLobbyUiEvent
}

internal class OnlineLobbyViewModel(
    private val matchManager: OnlineMatchManager
) : ViewModel(),
    StateHandler<OnlineLobbyUiState> by StateHandler(
        OnlineLobbyUiState(
            playerName = matchManager.getPlayerName(),
            localEndpointId = matchManager.localEndpointId.value,
            isNativeAvailable = matchManager.isNativeAvailable,
            lobbyState = matchManager.lobbyState.value
        )
    ),
    NavActionsEmitter by NavActionsEmitter() {

    private var navigatedGameId: String? = null

    init {
        if (matchManager.isNativeAvailable) {
            matchManager.ensureInitialized().onSuccess { id ->
                updateState { copy(localEndpointId = id) }
            }
            matchManager.startPresence("lobby")
        }
        matchManager.localEndpointId
            .onEach { id -> updateState { copy(localEndpointId = id) } }
            .launchIn(viewModelScope)

        matchManager.presence
            .onEach { presence -> updateState { copy(presence = presence) } }
            .launchIn(viewModelScope)

        matchManager.lobbyState
            .onEach { lobbyState ->
                updateState { copy(lobbyState = lobbyState) }
                if (lobbyState is OnlineLobbyState.Matched && navigatedGameId != lobbyState.match.gameId) {
                    navigatedGameId = lobbyState.match.gameId
                    emitNavAction(
                        NavigateTo(
                            route = GameplayRoute(
                                isPlayerWhite = lobbyState.match.localSideIsWhite,
                                isNewGame = true,
                                isTwoPlayerMode = false,
                                isOnlineMode = true
                            ),
                            options = navOptions {
                                popUpTo<MainRoute>()
                            }
                        )
                    )
                }
            }
            .launchIn(viewModelScope)
    }

    fun handleUiEvent(event: OnlineLobbyUiEvent) {
        when (event) {
            OnlineLobbyUiEvent.BackClicked -> onBackClicked()
            is OnlineLobbyUiEvent.PlayerNameChanged -> {
                val clean = event.value.replace("\n", "").take(20)
                matchManager.setPlayerName(clean)
                updateState { copy(playerName = clean) }
            }

            OnlineLobbyUiEvent.QuickMatchClicked -> {
                navigatedGameId = null
                updateState { copy(inputError = null) }
                // Single unified 3+0 Blitz Quick Match pool so a small community never splits queues.
                matchManager.startQuickMatch(
                    clockOn = true,
                    clockMinutes = QUICK_MATCH_MINUTES,
                    clockIncrementSec = QUICK_MATCH_INCREMENT_SECONDS
                )
            }

            OnlineLobbyUiEvent.OpenCreateConfigClicked -> {
                matchManager.clearError()
                updateState { copy(subScreen = OnlineSubScreen.CREATE_CONFIG, inputError = null) }
            }

            OnlineLobbyUiEvent.OpenJoinInputClicked -> {
                matchManager.clearError()
                updateState { copy(subScreen = OnlineSubScreen.JOIN_INPUT, inputError = null) }
            }

            is OnlineLobbyUiEvent.ColorPrefSelected -> updateState { copy(colorPref = event.pref) }
            OnlineLobbyUiEvent.ClockSwitchToggled -> updateState { copy(isClockOn = !isClockOn) }
            OnlineLobbyUiEvent.ClockMinusClicked -> updateState { copy(clockMinutes = MINUTES.previous(clockMinutes)) }
            OnlineLobbyUiEvent.ClockPlusClicked -> updateState { copy(clockMinutes = MINUTES.next(clockMinutes)) }
            OnlineLobbyUiEvent.ClockIncrementMinusClicked -> updateState {
                copy(clockIncrementSeconds = INCREMENT_SECONDS.previous(clockIncrementSeconds))
            }

            OnlineLobbyUiEvent.ClockIncrementPlusClicked -> updateState {
                copy(clockIncrementSeconds = INCREMENT_SECONDS.next(clockIncrementSeconds))
            }

            OnlineLobbyUiEvent.StartCreateRoomClicked -> {
                navigatedGameId = null
                updateState { copy(inputError = null) }
                matchManager.hostPrivateRoom(
                    colorPref = state.colorPref,
                    clockOn = state.isClockOn,
                    clockMinutes = state.clockMinutes,
                    clockIncrementSec = state.clockIncrementSeconds
                )
            }

            is OnlineLobbyUiEvent.JoinCodeChanged -> {
                updateState {
                    copy(
                        joinCodeInput = event.value.replace("\n", "").take(80),
                        inputError = null
                    )
                }
            }

            OnlineLobbyUiEvent.ConfirmJoinClicked -> {
                val input = state.joinCodeInput.trim()
                if (!RoomCode.isValidJoinTarget(input)) {
                    updateState { copy(inputError = "Enter a 6-character code or full peer ID.") }
                } else {
                    navigatedGameId = null
                    updateState { copy(inputError = null) }
                    matchManager.joinPrivateRoom(input)
                }
            }

            OnlineLobbyUiEvent.CancelActiveSessionClicked -> {
                matchManager.leaveMatch()
                updateState { copy(subScreen = OnlineSubScreen.MENU, inputError = null) }
            }

            OnlineLobbyUiEvent.DismissErrorClicked -> {
                matchManager.clearError()
                updateState { copy(inputError = null) }
            }
        }
    }

    private fun onBackClicked() {
        val active = state.lobbyState
        if (active !is OnlineLobbyState.Idle && active !is OnlineLobbyState.Error) {
            matchManager.leaveMatch()
            updateState { copy(subScreen = OnlineSubScreen.MENU, inputError = null) }
            return
        }
        if (active is OnlineLobbyState.Error) {
            matchManager.clearError()
        }
        if (state.subScreen != OnlineSubScreen.MENU) {
            updateState { copy(subScreen = OnlineSubScreen.MENU, inputError = null) }
            return
        }
        matchManager.stopPresence()
        viewModelScope.launch { emitNavAction(NavigateUp()) }
    }

    override fun onCleared() {
        super.onCleared()
        if (matchManager.activeMatch.value == null) {
            matchManager.stopPresence()
        }
    }

    private companion object {
        const val QUICK_MATCH_MINUTES = 3
        const val QUICK_MATCH_INCREMENT_SECONDS = 0
    }
}
