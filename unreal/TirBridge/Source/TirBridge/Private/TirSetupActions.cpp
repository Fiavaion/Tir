// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirSetupActions.h"

#include "EditorAssetLibrary.h"
#include "Editor.h"
#include "Engine/Selection.h"
#include "EngineUtils.h"
#include "Landscape.h"
#include "Materials/MaterialInterface.h"
#include "TirBridgeProtocol.h"
#include "TirBridgeSettings.h"
#include "TirEditorUtil.h"
#include "TirFoliageImporter.h"
#include "TirMaterials.h"
#include "TirSetup.h"

namespace
{
	const TCHAR* SetupsDir = TEXT("/Game/Tir/Setups");

	/** An asset-name-safe form of a landscape label: ASCII letters and digits, everything else "_". */
	FString LabelSlug(const FString& Label)
	{
		FString Out;
		for (const TCHAR C : Label)
		{
			const bool bOk = (C >= '0' && C <= '9') || (C >= 'a' && C <= 'z') || (C >= 'A' && C <= 'Z');
			Out.AppendChar(bOk ? C : TEXT('_'));
		}
		while (Out.Contains(TEXT("__")))
		{
			Out.ReplaceInline(TEXT("__"), TEXT("_"));
		}
		Out.TrimCharInline(TEXT('_'), nullptr);
		return Out.IsEmpty() ? FString(TEXT("Landscape")) : Out.Left(48);
	}

	bool SaveAssets()
	{
		return GetDefault<UTirBridgeSettings>()->bSaveAssets;
	}
}

FString FTirSetupAsk::Describe() const
{
	const FString What = bMaterial ? FString(TEXT("material")) : FString::Printf(TEXT("%s meshes"), *Kind);
	return FString::Printf(TEXT("%s (%s, %s)"), *Layer, *What, bGuess ? TEXT("guess") : TEXT("empty"));
}

namespace TirBridge
{
	TArray<FTirSetupAsk> PendingLayers(const ALandscape* Land, const TArray<FString>& MaterialLayers, const TArray<FString>& FoliageEmpty,
		const TMap<FString, FString>& FoliageKinds)
	{
		TArray<FTirSetupAsk> Out;
		for (const FString& Name : MaterialLayers)
		{
			const FTirMaterialSlot Slot = UTirSetup::ResolveMaterial(Land, Name);
			if (!Slot.NeedsChoice())
			{
				continue;
			}
			FTirSetupAsk Ask;
			Ask.Layer = Name;
			Ask.bMaterial = true;
			Ask.bGuess = Slot.IsSet() && Slot.bGuess;
			if (Slot.IsSet())
			{
				Ask.Choices.Add(Slot.Material.ToSoftObjectPath());
			}
			Out.Add(MoveTemp(Ask));
		}
		for (const FString& Name : FoliageEmpty)
		{
			FTirSetupAsk Ask;
			Ask.Layer = Name;
			Ask.bMaterial = false;
			Ask.Kind = FoliageKinds.Contains(Name) ? FoliageKinds[Name] : FString(TEXT("custom"));
			FTirFoliageSlot Slot;
			const bool bFound = UTirSetup::ResolveFoliage(Land, Name, Ask.Kind, Slot);
			if (bFound && !Slot.NeedsChoice())
			{
				// Decided: left out on purpose (or its meshes did not load, which the push warns about).
				continue;
			}
			if (bFound)
			{
				Ask.bGuess = Slot.bGuess;
				for (const FTirFoliageMesh& M : Slot.Meshes)
				{
					if (!M.Mesh.IsNull())
					{
						Ask.Choices.Add(M.Mesh.ToSoftObjectPath());
					}
				}
			}
			Out.Add(MoveTemp(Ask));
		}
		return Out;
	}

	ALandscape* ChosenLandscape()
	{
		if (GEditor)
		{
			TArray<ALandscapeProxy*> Selected;
			GEditor->GetSelectedActors()->GetSelectedObjects<ALandscapeProxy>(Selected);
			for (ALandscapeProxy* Proxy : Selected)
			{
				if (ALandscape* Land = Proxy ? Proxy->GetLandscapeActor() : nullptr)
				{
					return Land;
				}
			}
		}
		UWorld* World = EditorWorld();
		ALandscape* Only = nullptr;
		int32 Count = 0;
		for (TActorIterator<ALandscape> It(World); World && It; ++It)
		{
			Only = *It;
			++Count;
		}
		return Count == 1 ? Only : nullptr;
	}

	FTirApplyResult ApplyToLevel(FRunLog& Log)
	{
		FTirApplyResult R;
		UWorld* World = EditorWorld();
		if (!World)
		{
			R.Message = TEXT("there is no editor level");
			return R;
		}
		const bool bSave = SaveAssets();
		UTirSetup::EnsureProject(bSave, Log);
		int32 Tried = 0;
		for (TActorIterator<ALandscape> It(World); It; ++It)
		{
			const UMaterialInterface* Current = It->LandscapeMaterial;
			if (!Current || !Current->GetPathName().StartsWith(TEXT("/Game/Tir/Materials/"), ESearchCase::CaseSensitive))
			{
				continue;
			}
			++Tried;
			TArray<FString> Warnings;
			FString Error;
			if (ReapplyLandscapeMaterial(*It, bSave, Warnings, Log, Error))
			{
				R.Landscapes.Add(It->GetActorLabel());
			}
			else
			{
				R.Warnings.Add(Error);
			}
			R.Warnings.Append(Warnings);
		}
		if (Tried == 0)
		{
			R.Warnings.Add(TEXT("no landscape carries Tir's textured material yet, so no material was built: push from Tir once"));
		}
		const FTirFoliageResult F = FTirInstancedFoliageImporter::RebuildAll(Log);
		R.FoliageLayers = F.Layers;
		R.FoliageEmpty = F.EmptyLayers;
		R.bOk = !R.Landscapes.IsEmpty() || !F.Layers.IsEmpty();
		R.Message = FString::Printf(TEXT("material built again on %d landscape(s); foliage: %d layer(s) placed, %d left out"), R.Landscapes.Num(),
			F.Layers.Num(), F.EmptyLayers.Num());
		for (const FString& W : R.Warnings)
		{
			Log.Add(TEXT("WARNING: ") + W);
		}
		Log.Add(TEXT("apply to level: ") + R.Message);
		return R;
	}

	FString UseSeparateSetup(ALandscape* Land, FRunLog& Log, FString& OutError)
	{
		if (!Land)
		{
			OutError = TEXT("select the landscape first (the level has none, or more than one)");
			return FString();
		}
		if (const UTirSetup* Own = UTirSetup::FindOverride(Land))
		{
			Log.Add(FString::Printf(TEXT("%s already has its own set-up %s"), *Land->GetActorLabel(), *Own->GetPackage()->GetName()));
			return Own->GetPackage()->GetName();
		}
		const bool bSave = SaveAssets();
		const UTirSetup* Project = UTirSetup::EnsureProject(bSave, Log);
		if (!Project)
		{
			OutError = FString::Printf(TEXT("%s could not be made"), UTirSetup::ProjectPath);
			return FString();
		}
		const FString Base = FString::Printf(TEXT("%s/TirSetup_%s"), SetupsDir, *LabelSlug(Land->GetActorLabel()));
		FString Path = Base;
		for (int32 N = 2; UEditorAssetLibrary::DoesAssetExist(Path); ++N)
		{
			Path = FString::Printf(TEXT("%s_%d"), *Base, N);
		}
		UObject* Copy = UEditorAssetLibrary::DuplicateAsset(UTirSetup::ProjectPath, Path);
		if (!Cast<UTirSetup>(Copy))
		{
			OutError = FString::Printf(TEXT("%s could not be copied to %s"), UTirSetup::ProjectPath, *Path);
			return FString();
		}
		SaveTirAsset(Copy, bSave, Log);
		Land->Modify();
		Land->Tags.RemoveAll([](const FName& T) { return T.ToString().StartsWith(UTirSetup::OverrideTag, ESearchCase::CaseSensitive); });
		Land->Tags.Add(FName(*(FString(UTirSetup::OverrideTag) + Path)));
		Log.Add(FString::Printf(TEXT("%s now uses its own set-up %s (a copy of %s)"), *Land->GetActorLabel(), *Path, UTirSetup::ProjectPath));
		return Path;
	}

	FTirApplyResult UseChoices(ALandscape* Land, const TArray<FTirSetupAsk>& Asks, FRunLog& Log)
	{
		UTirSetup* Setup = UTirSetup::Active(Land, SaveAssets(), Log);
		if (!Setup)
		{
			FTirApplyResult R;
			R.Message = FString::Printf(TEXT("%s could not be made"), UTirSetup::ProjectPath);
			return R;
		}
		Setup->Modify();
		TArray<FString> Skipped;
		for (const FTirSetupAsk& A : Asks)
		{
			const bool bEmpty = A.bLeaveEmpty || A.Choices.IsEmpty();
			if (A.bMaterial)
			{
				// Read again now: a slot decided in the Tír tab while the window was open is the student's newer choice.
				if (const FTirMaterialSlot Now = UTirSetup::ResolveMaterial(Land, A.Layer); Now.IsDecided() && !Now.bGuess)
				{
					Skipped.Add(A.Layer);
					continue;
				}
				FTirMaterialSlot& Slot = Setup->Materials.FindOrAdd(A.Layer);
				Slot.Material = bEmpty ? TSoftObjectPtr<UMaterialInterface>() : TSoftObjectPtr<UMaterialInterface>(A.Choices[0]);
				Slot.bGuess = false;
				Slot.bDecided = true;
				Log.Add(FString::Printf(TEXT("set-up: %s material %s"), *A.Layer, Slot.IsSet() ? *Slot.Material.ToString() : TEXT("none (Tir's textures)")));
				continue;
			}
			FTirFoliageSlot Now;
			if (UTirSetup::ResolveFoliage(Land, A.Layer, A.Kind, Now) && Now.IsDecided() && !Now.bGuess)
			{
				Skipped.Add(A.Layer);
				continue;
			}
			if (bEmpty)
			{
				// Left out: the layer's own slot, decided without meshes; its kind's slot stays for other layers.
				FTirFoliageSlot* Own = Setup->Layers.Find(A.Layer);
				if (!Own)
				{
					Own = &Setup->Layers.Add(A.Layer, FTirFoliageSlot::ForKind(A.Kind));
				}
				Own->Meshes.Reset();
				Own->bGuess = false;
				Own->bDecided = true;
				Log.Add(FString::Printf(TEXT("set-up: %s (%s) left out"), *A.Layer, *A.Kind));
				continue;
			}
			// The layer's own slot when it has one, else its kind's (where the folder search puts guesses).
			FTirFoliageSlot* Slot = Setup->Layers.Find(A.Layer);
			if (!Slot)
			{
				Slot = Setup->Kinds.Find(A.Kind);
			}
			if (!Slot)
			{
				Slot = &Setup->Kinds.Add(A.Kind, FTirFoliageSlot::ForKind(A.Kind));
			}
			TArray<FTirFoliageMesh> Meshes;
			for (const FSoftObjectPath& P : A.Choices)
			{
				const FTirFoliageMesh* Had = Slot->Meshes.FindByPredicate([&P](const FTirFoliageMesh& M) { return M.Mesh.ToSoftObjectPath() == P; });
				FTirFoliageMesh M;
				M.Mesh = TSoftObjectPtr<UObject>(P);
				M.Weight = Had ? Had->Weight : 1;
				Meshes.Add(M);
			}
			Slot->Meshes = MoveTemp(Meshes);
			Slot->bGuess = false;
			Slot->bDecided = true;
			Log.Add(FString::Printf(TEXT("set-up: %s (%s) %d mesh(es)"), *A.Layer, *A.Kind, Slot->Meshes.Num()));
		}
		if (!Skipped.IsEmpty())
		{
			Log.Add(FString::Printf(TEXT("set-up: not changed, decided meanwhile in the Tir tab: %s"), *FString::Join(Skipped, TEXT(", "))));
		}
		UTirSetup::SaveSetup(Setup, Log);
		FTirApplyResult R = ApplyToLevel(Log);
		R.Skipped = MoveTemp(Skipped);
		return R;
	}
}
