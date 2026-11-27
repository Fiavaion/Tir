// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// The window a push opens in an interactive editor when some of its layers have no decided material or meshes: one
// row per layer with pickers holding the folder search's guesses and a box to choose none (Use Tír's textures, Leave
// this layer out), Use these (decide every listed layer, save, apply) and Later.
#pragma once

#include "CoreMinimal.h"
#include "TirSetupActions.h"
#include "Widgets/DeclarativeSyntaxSupport.h"
#include "Widgets/SCompoundWidget.h"

class ALandscape;
class FAssetThumbnailPool;
class SVerticalBox;
class SWindow;

class STirSetupWindow : public SCompoundWidget
{
public:
	SLATE_BEGIN_ARGS(STirSetupWindow) {}
	SLATE_END_ARGS()

	void Construct(const FArguments& InArgs, TWeakObjectPtr<ALandscape> InLandscape, const TArray<FTirSetupAsk>& InAsks);

	/**
	 * True when the window may open: an interactive editor (not -unattended, not a commandlet or automation run, Slate up,
	 * no -TirBridgeNoWatch). Pushes a script drives never ask.
	 */
	static bool CanOpen();

	/** Open (or replace) the window for a push's layers. Not modal. */
	static void Open(ALandscape* Landscape, const TArray<FTirSetupAsk>& Asks);

private:
	void RebuildRow(int32 Index);
	TSharedRef<SWidget> MakePicker(int32 Index, int32 Choice);
	FReply UseThese();
	FReply Later();

	TWeakObjectPtr<ALandscape> Landscape;
	TArray<FTirSetupAsk> Asks;
	TArray<TSharedPtr<SVerticalBox>> Rows;
	TSharedPtr<FAssetThumbnailPool> Thumbnails;
	FText Status;
};
