package com.mudita.chess.gameplay.model

import androidx.annotation.StringRes

internal data class ParticipantUi(
    @StringRes val nameResId: Int,
    val isWhite: Boolean,
    val isSelected: Boolean,
    /** The time left, e.g. "9:58", or null in a game without a clock. */
    val clock: String? = null,
    /** Display name override for online opponents. */
    val customName: String? = null
)
