package com.mudita.chess.online.di

import com.mudita.chess.online.OnlineLobbyViewModel
import org.koin.core.module.dsl.viewModelOf
import org.koin.dsl.module

val onlineModule = module {
    viewModelOf(::OnlineLobbyViewModel)
}
