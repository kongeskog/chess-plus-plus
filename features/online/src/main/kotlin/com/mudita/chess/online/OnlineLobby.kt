@file:JvmName("OnlineLobbyComposable")

package com.mudita.chess.online

import android.content.ClipData
import android.content.ClipboardManager
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.mudita.chess.navigation.AppNavigator
import com.mudita.chess.navigation.NavActionsEffect
import com.mudita.chess.online.OnlineLobbyUiEvent.BackClicked
import com.mudita.chess.online.OnlineLobbyUiEvent.CancelActiveSessionClicked
import com.mudita.chess.online.OnlineLobbyUiEvent.ClockIncrementMinusClicked
import com.mudita.chess.online.OnlineLobbyUiEvent.ClockIncrementPlusClicked
import com.mudita.chess.online.OnlineLobbyUiEvent.ClockMinusClicked
import com.mudita.chess.online.OnlineLobbyUiEvent.ClockPlusClicked
import com.mudita.chess.online.OnlineLobbyUiEvent.ClockSwitchToggled
import com.mudita.chess.online.OnlineLobbyUiEvent.ColorPrefSelected
import com.mudita.chess.online.OnlineLobbyUiEvent.ConfirmJoinClicked
import com.mudita.chess.online.OnlineLobbyUiEvent.DismissErrorClicked
import com.mudita.chess.online.OnlineLobbyUiEvent.JoinCodeChanged
import com.mudita.chess.online.OnlineLobbyUiEvent.OpenCreateConfigClicked
import com.mudita.chess.online.OnlineLobbyUiEvent.OpenJoinInputClicked
import com.mudita.chess.online.OnlineLobbyUiEvent.PlayerNameChanged
import com.mudita.chess.online.OnlineLobbyUiEvent.QuickMatchClicked
import com.mudita.chess.online.OnlineLobbyUiEvent.StartCreateRoomClicked
import com.mudita.chess.p2p.OnlineColorPref
import com.mudita.chess.p2p.OnlineLobbyState
import com.mudita.chess.p2p.OnlinePresence
import com.mudita.chess.ui.compontent.SwitchOption
import com.mudita.chess.ui.design.AppButtonAttributes
import com.mudita.chess.ui.design.AppHorizontalDivider
import com.mudita.chess.ui.design.AppIconButton
import com.mudita.chess.ui.design.AppPrimaryButton
import com.mudita.chess.ui.design.AppSecondaryButton
import com.mudita.chess.ui.design.AppTopAppBar
import com.mudita.chess.ui.design.AppTypography500
import com.mudita.chess.ui.design.AppTypography900
import com.mudita.chess.ui.design.eInkFrame
import com.mudita.mmd.components.text_field.TextFieldMMD
import org.koin.androidx.compose.koinViewModel
import com.mudita.chess.frontitude.R as RFrontitude
import com.mudita.chess.ui.R as RCommonUi

@Composable
fun OnlineLobby(navigator: AppNavigator) {
    val viewModel: OnlineLobbyViewModel = koinViewModel()
    val uiState by viewModel.states.collectAsState()

    BackHandler { viewModel.handleUiEvent(BackClicked) }
    OnlineLobbyScreen(uiState = uiState, uiEvent = viewModel::handleUiEvent)
    NavActionsEffect(actions = viewModel.navActions, navigator = navigator)
}

@Composable
private fun OnlineLobbyScreen(
    uiState: OnlineLobbyUiState,
    uiEvent: (OnlineLobbyUiEvent) -> Unit
) {
    val title = when (uiState.lobbyState) {
        is OnlineLobbyState.Hosting -> stringResource(RFrontitude.string.chess_online_create_room)
        is OnlineLobbyState.Connecting,
        is OnlineLobbyState.Searching -> stringResource(RFrontitude.string.chess_online_quick_match)
        is OnlineLobbyState.Joining -> stringResource(RFrontitude.string.chess_online_join_room)
        else -> when (uiState.subScreen) {
            OnlineSubScreen.MENU -> stringResource(RFrontitude.string.chess_online_title)
            OnlineSubScreen.CREATE_CONFIG -> stringResource(RFrontitude.string.chess_online_create_room)
            OnlineSubScreen.JOIN_INPUT -> stringResource(RFrontitude.string.chess_online_join_room)
        }
    }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        topBar = {
            AppTopAppBar(
                title = title,
                onNavigationIconClick = { uiEvent(BackClicked) }
            )
        }
    ) { contentPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(contentPadding)
                .padding(horizontal = 12.dp, vertical = 12.dp)
        ) {
            if (!uiState.isNativeAvailable) {
                ErrorCard(
                    message = stringResource(RFrontitude.string.chess_online_error_native_missing),
                    onDismiss = { uiEvent(BackClicked) }
                )
                return@Column
            }

            when (val lobby = uiState.lobbyState) {
                is OnlineLobbyState.Hosting -> HostingContent(lobby, uiEvent)
                is OnlineLobbyState.Connecting -> SearchingContent(
                    statusText = lobby.message.ifBlank { stringResource(RFrontitude.string.chess_online_status_connecting) },
                    presence = uiState.presence,
                    uiEvent = uiEvent
                )

                is OnlineLobbyState.Searching -> SearchingContent(
                    statusText = lobby.message.ifBlank { stringResource(RFrontitude.string.chess_online_status_searching) },
                    presence = uiState.presence,
                    uiEvent = uiEvent
                )

                is OnlineLobbyState.Joining -> JoiningContent(lobby, uiEvent)
                is OnlineLobbyState.Matched -> SearchingContent(
                    statusText = stringResource(RFrontitude.string.chess_online_status_handshaking),
                    presence = uiState.presence,
                    uiEvent = uiEvent
                )

                is OnlineLobbyState.Error -> {
                    ErrorCard(
                        message = lobby.message,
                        onDismiss = { uiEvent(DismissErrorClicked) }
                    )
                }

                OnlineLobbyState.Idle -> when (uiState.subScreen) {
                    OnlineSubScreen.MENU -> MenuContent(uiState, uiEvent)
                    OnlineSubScreen.CREATE_CONFIG -> CreateConfigContent(uiState, uiEvent)
                    OnlineSubScreen.JOIN_INPUT -> JoinInputContent(uiState, uiEvent)
                }
            }
        }
    }
}

@Composable
private fun ColumnScope.MenuContent(
    uiState: OnlineLobbyUiState,
    uiEvent: (OnlineLobbyUiEvent) -> Unit
) {
    val context = LocalContext.current
    var idCopied by remember { mutableStateOf(false) }

    Text(
        text = stringResource(RFrontitude.string.chess_online_player_name_label),
        style = AppTypography900.titleMedium
    )
    Spacer(modifier = Modifier.height(8.dp))
    TextFieldMMD(
        value = uiState.playerName,
        onValueChange = { uiEvent(PlayerNameChanged(it)) },
        modifier = Modifier
            .fillMaxWidth()
            .border(BorderStroke(2.dp, MaterialTheme.colorScheme.onSurface), RoundedCornerShape(8.dp)),
        singleLine = true,
        keyboardOptions = KeyboardOptions(
            capitalization = KeyboardCapitalization.Words,
            imeAction = ImeAction.Done
        )
    )

    Spacer(modifier = Modifier.height(20.dp))

    AppPrimaryButton(
        modifier = Modifier.fillMaxWidth(),
        text = stringResource(RFrontitude.string.chess_online_quick_match),
        size = AppButtonAttributes.Large,
        onClick = { uiEvent(QuickMatchClicked) }
    )
    Spacer(modifier = Modifier.height(6.dp))
    Text(
        text = formatQuickMatchSubtitle(uiState.presence),
        style = AppTypography500.labelSmall,
        modifier = Modifier.fillMaxWidth(),
        textAlign = TextAlign.Center
    )

    Spacer(modifier = Modifier.height(16.dp))

    AppSecondaryButton(
        modifier = Modifier.fillMaxWidth(),
        text = stringResource(RFrontitude.string.chess_online_create_room),
        attributes = AppButtonAttributes.Large,
        onClick = { uiEvent(OpenCreateConfigClicked) }
    )

    Spacer(modifier = Modifier.height(12.dp))

    AppSecondaryButton(
        modifier = Modifier.fillMaxWidth(),
        text = stringResource(RFrontitude.string.chess_online_join_room),
        attributes = AppButtonAttributes.Large,
        onClick = { uiEvent(OpenJoinInputClicked) }
    )

    Spacer(modifier = Modifier.weight(1f))

    val peerId = uiState.localEndpointId
    if (!peerId.isNullOrBlank()) {
        AppHorizontalDivider(modifier = Modifier.fillMaxWidth())
        Spacer(modifier = Modifier.height(8.dp))
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = stringResource(RFrontitude.string.chess_online_direct_id_label),
                    style = AppTypography900.labelSmall
                )
                Text(
                    text = "${peerId.take(10)}…${peerId.takeLast(6)}",
                    style = AppTypography500.labelSmall.copy(fontFamily = FontFamily.Monospace)
                )
            }
            Spacer(modifier = Modifier.width(8.dp))
            AppSecondaryButton(
                text = if (idCopied) {
                    stringResource(RFrontitude.string.chess_online_code_copied)
                } else {
                    stringResource(RFrontitude.string.chess_online_copy_id)
                },
                attributes = AppButtonAttributes.Small.copy(textStyle = AppTypography900.labelSmall),
                onClick = {
                    val cm = context.getSystemService(ClipboardManager::class.java)
                    cm?.setPrimaryClip(ClipData.newPlainText("Chess++ Peer ID", peerId))
                    idCopied = true
                }
            )
        }
    }
}

@Composable
private fun ColumnScope.CreateConfigContent(
    uiState: OnlineLobbyUiState,
    uiEvent: (OnlineLobbyUiEvent) -> Unit
) {
    Text(
        text = stringResource(RFrontitude.string.chess_online_color_label),
        style = AppTypography900.titleMedium
    )
    Spacer(modifier = Modifier.height(12.dp))
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        ColorChoiceButton(
            modifier = Modifier.weight(1f),
            label = stringResource(RFrontitude.string.common_label_white),
            selected = uiState.colorPref == OnlineColorPref.WHITE,
            onClick = { uiEvent(ColorPrefSelected(OnlineColorPref.WHITE)) }
        )
        ColorChoiceButton(
            modifier = Modifier.weight(1f),
            label = stringResource(RFrontitude.string.chess_online_color_random),
            selected = uiState.colorPref == OnlineColorPref.RANDOM,
            onClick = { uiEvent(ColorPrefSelected(OnlineColorPref.RANDOM)) }
        )
        ColorChoiceButton(
            modifier = Modifier.weight(1f),
            label = stringResource(RFrontitude.string.common_label_black),
            selected = uiState.colorPref == OnlineColorPref.BLACK,
            onClick = { uiEvent(ColorPrefSelected(OnlineColorPref.BLACK)) }
        )
    }

    Spacer(modifier = Modifier.height(16.dp))

    SwitchOption(
        modifier = Modifier.fillMaxWidth(),
        text = stringResource(RFrontitude.string.chess_optionsmenu_clock),
        textStyle = AppTypography900.titleMedium,
        isSwitchedOn = uiState.isClockOn,
        onSwitchToggle = { uiEvent(ClockSwitchToggled) }
    )

    if (uiState.isClockOn) {
        Spacer(modifier = Modifier.height(8.dp))
        ClockStepRow(
            label = stringResource(RFrontitude.string.chess_optionsmenu_clock_each),
            value = stringResource(RFrontitude.string.chess_optionsmenu_clock_minutes, uiState.clockMinutes),
            minusCd = stringResource(RFrontitude.string.chess_cd_clock_less),
            plusCd = stringResource(RFrontitude.string.chess_cd_clock_more),
            onMinus = { uiEvent(ClockMinusClicked) },
            onPlus = { uiEvent(ClockPlusClicked) }
        )
        ClockStepRow(
            label = stringResource(RFrontitude.string.chess_optionsmenu_clock_increment),
            value = stringResource(RFrontitude.string.chess_optionsmenu_clock_seconds, uiState.clockIncrementSeconds),
            minusCd = stringResource(RFrontitude.string.chess_cd_increment_less),
            plusCd = stringResource(RFrontitude.string.chess_cd_increment_more),
            onMinus = { uiEvent(ClockIncrementMinusClicked) },
            onPlus = { uiEvent(ClockIncrementPlusClicked) }
        )
    }

    Spacer(modifier = Modifier.weight(1f))

    AppPrimaryButton(
        modifier = Modifier.fillMaxWidth(),
        text = stringResource(RFrontitude.string.chess_online_start_room_button),
        size = AppButtonAttributes.Large,
        onClick = { uiEvent(StartCreateRoomClicked) }
    )
}

@Composable
private fun ColorChoiceButton(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier
) {
    AppSecondaryButton(
        modifier = modifier,
        text = label,
        attributes = AppButtonAttributes(
            height = 48.dp,
            borderStrokeWidth = if (selected) 4.dp else 2.dp,
            textStyle = AppTypography900.labelMedium,
            isLabelShrunkToFit = true
        ),
        onClick = onClick
    )
}

@Composable
private fun ClockStepRow(
    label: String,
    value: String,
    minusCd: String,
    plusCd: String,
    onMinus: () -> Unit,
    onPlus: () -> Unit
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically
    ) {
        Text(
            modifier = Modifier
                .weight(1f)
                .padding(end = 8.dp),
            text = label,
            style = AppTypography900.titleMedium
        )
        AppIconButton(
            iconResId = RCommonUi.drawable.ic_minus_circle_border,
            contentDescription = minusCd,
            iconSize = 21.75.dp,
            touchAreaPadding = PaddingValues(0.dp),
            onClick = onMinus
        )
        Text(
            modifier = Modifier.widthIn(min = 72.dp),
            text = value,
            textAlign = TextAlign.Center,
            maxLines = 1,
            style = AppTypography500.labelSmall
        )
        AppIconButton(
            iconResId = RCommonUi.drawable.ic_plus_circle_border,
            contentDescription = plusCd,
            iconSize = 21.75.dp,
            touchAreaPadding = PaddingValues(0.dp),
            onClick = onPlus
        )
    }
}

@Composable
private fun ColumnScope.JoinInputContent(
    uiState: OnlineLobbyUiState,
    uiEvent: (OnlineLobbyUiEvent) -> Unit
) {
    Text(
        text = stringResource(RFrontitude.string.chess_online_enter_code_label),
        style = AppTypography900.titleMedium
    )
    Spacer(modifier = Modifier.height(12.dp))
    TextFieldMMD(
        value = uiState.joinCodeInput,
        onValueChange = { uiEvent(JoinCodeChanged(it)) },
        placeholder = {
            Text(
                text = stringResource(RFrontitude.string.chess_online_enter_code_placeholder),
                style = AppTypography500.bodyMedium
            )
        },
        modifier = Modifier
            .fillMaxWidth()
            .border(BorderStroke(2.dp, MaterialTheme.colorScheme.onSurface), RoundedCornerShape(8.dp)),
        singleLine = true,
        keyboardOptions = KeyboardOptions(
            capitalization = KeyboardCapitalization.Characters,
            imeAction = ImeAction.Go
        ),
        keyboardActions = KeyboardActions(onGo = { uiEvent(ConfirmJoinClicked) })
    )
    if (uiState.inputError != null) {
        Spacer(modifier = Modifier.height(12.dp))
        Text(
            text = uiState.inputError,
            style = AppTypography900.labelMedium
        )
    }
    Spacer(modifier = Modifier.weight(1f))
    AppPrimaryButton(
        modifier = Modifier.fillMaxWidth(),
        text = stringResource(RFrontitude.string.chess_online_join_button),
        size = AppButtonAttributes.Large,
        onClick = { uiEvent(ConfirmJoinClicked) }
    )
}

@Composable
private fun ColumnScope.HostingContent(
    lobby: OnlineLobbyState.Hosting,
    uiEvent: (OnlineLobbyUiEvent) -> Unit
) {
    val context = LocalContext.current
    var copied by remember(lobby.code) { mutableStateOf(false) }

    Spacer(modifier = Modifier.height(16.dp))
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .eInkFrame()
            .padding(20.dp),
        horizontalAlignment = Alignment.CenterHorizontally
    ) {
        Text(
            text = stringResource(RFrontitude.string.chess_online_room_code_label),
            style = AppTypography900.titleMedium,
            textAlign = TextAlign.Center
        )
        Spacer(modifier = Modifier.height(16.dp))
        Text(
            text = lobby.code,
            style = AppTypography900.displaySmall.copy(
                fontSize = 36.sp,
                fontWeight = FontWeight.Black,
                fontFamily = FontFamily.Monospace,
                letterSpacing = 3.sp
            ),
            textAlign = TextAlign.Center
        )
        Spacer(modifier = Modifier.height(16.dp))
        Text(
            text = if (lobby.isReady) {
                stringResource(RFrontitude.string.chess_online_status_waiting)
            } else {
                stringResource(RFrontitude.string.chess_online_status_connecting)
            },
            style = AppTypography500.bodyMedium,
            textAlign = TextAlign.Center
        )
    }

    Spacer(modifier = Modifier.height(16.dp))

    AppSecondaryButton(
        modifier = Modifier.fillMaxWidth(),
        text = if (copied) {
            stringResource(RFrontitude.string.chess_online_code_copied)
        } else {
            stringResource(RFrontitude.string.chess_online_copy_code)
        },
        attributes = AppButtonAttributes.Large,
        onClick = {
            val cm = context.getSystemService(ClipboardManager::class.java)
            cm?.setPrimaryClip(ClipData.newPlainText("Chess++ Room Code", lobby.code))
            copied = true
        }
    )

    Spacer(modifier = Modifier.weight(1f))

    AppSecondaryButton(
        modifier = Modifier.fillMaxWidth(),
        text = stringResource(RFrontitude.string.common_dialog_button_cancel),
        attributes = AppButtonAttributes.Large,
        onClick = { uiEvent(CancelActiveSessionClicked) }
    )
}

@Composable
private fun ColumnScope.SearchingContent(
    statusText: String,
    presence: OnlinePresence,
    uiEvent: (OnlineLobbyUiEvent) -> Unit
) {
    Spacer(modifier = Modifier.weight(1f))
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .eInkFrame()
            .padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally
    ) {
        Image(
            painter = painterResource(RCommonUi.drawable.spinner),
            contentDescription = null
        )
        Spacer(modifier = Modifier.height(16.dp))
        Text(
            text = statusText,
            style = AppTypography900.titleMedium,
            textAlign = TextAlign.Center
        )
        if (presence.isReady) {
            Spacer(modifier = Modifier.height(10.dp))
            Text(
                text = formatPresenceSummary(presence),
                style = AppTypography500.bodyMedium,
                textAlign = TextAlign.Center
            )
        }
    }
    Spacer(modifier = Modifier.weight(1f))
    AppSecondaryButton(
        modifier = Modifier.fillMaxWidth(),
        text = stringResource(RFrontitude.string.common_dialog_button_cancel),
        attributes = AppButtonAttributes.Large,
        onClick = { uiEvent(CancelActiveSessionClicked) }
    )
}

private fun formatQuickMatchSubtitle(presence: OnlinePresence): String = when {
    !presence.isReady -> "3+0 Blitz · Checking who's online…"
    presence.searching > 0 -> "3+0 Blitz · ${presence.online} online · ${presence.searching} searching"
    presence.online > 1 -> "3+0 Blitz · ${presence.online} online now"
    else -> "3+0 Blitz · 1 online (you)"
}

private fun formatPresenceSummary(presence: OnlinePresence): String = when {
    presence.searching > 1 -> "${presence.online} online · ${presence.searching} searching"
    presence.online > 1 -> "${presence.online} online · waiting for match"
    else -> "1 online · waiting for another player"
}

@Composable
private fun ColumnScope.JoiningContent(
    lobby: OnlineLobbyState.Joining,
    uiEvent: (OnlineLobbyUiEvent) -> Unit
) {
    Spacer(modifier = Modifier.weight(1f))
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .eInkFrame()
            .padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally
    ) {
        Image(
            painter = painterResource(RCommonUi.drawable.spinner),
            contentDescription = null
        )
        Spacer(modifier = Modifier.height(16.dp))
        Text(
            text = lobby.target,
            style = AppTypography900.titleLarge.copy(fontFamily = FontFamily.Monospace),
            textAlign = TextAlign.Center,
            maxLines = 1
        )
        Spacer(modifier = Modifier.height(8.dp))
        Text(
            text = lobby.message.ifBlank { stringResource(RFrontitude.string.chess_online_status_joining) },
            style = AppTypography500.bodyMedium,
            textAlign = TextAlign.Center
        )
    }
    Spacer(modifier = Modifier.weight(1f))
    AppSecondaryButton(
        modifier = Modifier.fillMaxWidth(),
        text = stringResource(RFrontitude.string.common_dialog_button_cancel),
        attributes = AppButtonAttributes.Large,
        onClick = { uiEvent(CancelActiveSessionClicked) }
    )
}

@Composable
private fun ColumnScope.ErrorCard(
    message: String,
    onDismiss: () -> Unit
) {
    Spacer(modifier = Modifier.weight(1f))
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .eInkFrame()
            .padding(20.dp),
        horizontalAlignment = Alignment.CenterHorizontally
    ) {
        Text(
            text = message,
            style = AppTypography500.bodyMedium,
            textAlign = TextAlign.Center
        )
        Spacer(modifier = Modifier.height(20.dp))
        AppPrimaryButton(
            modifier = Modifier.fillMaxWidth(),
            text = stringResource(RFrontitude.string.chess_online_try_again),
            size = AppButtonAttributes.Large,
            onClick = onDismiss
        )
    }
    Spacer(modifier = Modifier.weight(1f))
}
