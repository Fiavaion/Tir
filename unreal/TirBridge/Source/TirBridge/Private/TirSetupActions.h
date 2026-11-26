// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// What the Tír tab, the set-up window and their Python twins (UTirBridgeLibrary) do with the set-up: which of a push's
// layers still need a choice, Apply to level (material and foliage from the current slots, no push), a separate set-up
// for one landscape, and Use these.
#pragma once

#include "CoreMinimal.h"
#include "UObject/SoftObjectPath.h"

class ALandscape;
namespace TirBridge
{
	struct FRunLog;
}

/** A Tír layer of a push whose slot is undecided or only a guess. */
struct FTirSetupAsk
{
	FString Layer;
	/** A foliage layer's kind (conifer, rocks, ...); empty for a material layer. */
	FString Kind;
	bool bMaterial = true;
	/** The slot holds guesses (else it is empty). */
	bool bGuess = false;
	/** What the slot holds now: the guessed material, or the guessed meshes. The window's pickers start from these. */
	TArray<FSoftObjectPath> Choices;
	/**
	 * The student's answer is "none": Tír's own textures for a material layer, the layer left out for a foliage layer.
	 * Choices are then ignored.
	 */
	bool bLeaveEmpty = false;

	/** "Grass (material, guess)", "Conifers (conifer meshes, empty)". */
	FString Describe() const;
};

/** What Apply to level did. */
struct FTirApplyResult
{
	bool bOk = false;
	/** Landscapes whose material was built again from the slots. */
	TArray<FString> Landscapes;
	TArray<FString> FoliageLayers;
	TArray<FString> FoliageEmpty;
	/** Use these: layers not written because their slot was decided meanwhile (in the Tír tab). */
	TArray<FString> Skipped;
	TArray<FString> Warnings;
	FString Message;
};

namespace TirBridge
{
	/**
	 * The push's layers that have no decided choice for `Land`: material layers whose slot (the landscape's own set-up,
	 * else the project's) is undecided or a guess, and the foliage layers the push left out (`FoliageEmpty`, kinds by
	 * name) whose slot is undecided or a guess. A layer decided empty (Tír's textures, left out) is not asked again.
	 */
	TArray<FTirSetupAsk> PendingLayers(const ALandscape* Land, const TArray<FString>& MaterialLayers, const TArray<FString>& FoliageEmpty,
		const TMap<FString, FString>& FoliageKinds);

	/** The landscape selected in the editor, else the level's only one; null otherwise. */
	ALandscape* ChosenLandscape();

	/**
	 * Apply to level: every landscape with Tír's textured material gets it built again from the current slots and its last
	 * push's spec, and all Tír foliage is placed again from its points (RebuildAll). No push is needed.
	 */
	FTirApplyResult ApplyToLevel(FRunLog& Log);

	/**
	 * Use a separate set-up for this landscape: a copy of the project's at /Game/Tir/Setups/TirSetup_<label>, named by the
	 * landscape's TirSetup=<path> tag. A landscape that has one already keeps it. The set-up's path, or "" with OutError.
	 */
	FString UseSeparateSetup(ALandscape* Land, FRunLog& Log, FString& OutError);

	/**
	 * Use these: `Asks` (with the window's choices) go into the landscape's active set-up as decided slots (guesses
	 * unticked; bLeaveEmpty or an emptied picker decides the slot empty: Tír's textures, or a foliage layer's own slot
	 * left without meshes), the set-up is saved, and the level is applied. A layer whose slot is decided and not a guess
	 * by now (set meanwhile in the Tír tab; the set-up is read again here) is not written but listed in Skipped.
	 */
	FTirApplyResult UseChoices(ALandscape* Land, const TArray<FTirSetupAsk>& Asks, FRunLog& Log);
}
