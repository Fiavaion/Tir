// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirBridgeLibrary.h"

#include "Policies/CondensedJsonPrintPolicy.h"
#include "Serialization/JsonReader.h"
#include "Serialization/JsonSerializer.h"
#include "Serialization/JsonWriter.h"
#include "TirBridgeModule.h"
#include "TirBridgeProtocol.h"
#include "TirBridgeWatcher.h"
#include "Components/InstancedSkinnedMeshComponent.h"
#include "Components/InstancedStaticMeshComponent.h"
#include "Editor/EditorEngine.h"
#include "EngineUtils.h"
#include "Landscape.h"
#include "LandscapeInfo.h"
#include "TirEditorUtil.h"
#include "TirFoliageImporter.h"
#include "TirSetup.h"
#include "TirSetupActions.h"
#include "TirSplines.h"
#include "Materials/MaterialInterface.h"

static FString ToText(const TSharedPtr<FJsonObject>& Object)
{
	if (!Object.IsValid())
	{
		return FString();
	}
	FString Text;
	const TSharedRef<TJsonWriter<TCHAR, TCondensedJsonPrintPolicy<TCHAR>>> Writer = TJsonWriterFactory<TCHAR, TCondensedJsonPrintPolicy<TCHAR>>::Create(&Text);
	FJsonSerializer::Serialize(Object.ToSharedRef(), Writer);
	return Text;
}

FString UTirBridgeLibrary::ProcessPush(const FString& LayerFolder, bool bForce)
{
	return ToText(FTirBridgeModule::Get().Watcher().ProcessPush(LayerFolder, bForce));
}

FString UTirBridgeLibrary::ProcessPull(const FString& LayerFolder, bool bForce)
{
	return ToText(FTirBridgeModule::Get().Watcher().ProcessPull(LayerFolder, bForce));
}

FString UTirBridgeLibrary::GetBridgeRoot()
{
	return TirBridge::ResolveBridgeRoot();
}

FString UTirBridgeLibrary::CreateLandscape(int32 ComponentsPerSide, int32 SectionsPerComponent, int32 QuadsPerSection)
{
	// The layouts Unreal's New Landscape panel offers.
	const bool bQuadsOk = QuadsPerSection == 7 || QuadsPerSection == 15 || QuadsPerSection == 31 || QuadsPerSection == 63
		|| QuadsPerSection == 127 || QuadsPerSection == 255;
	UWorld* World = TirBridge::EditorWorld();
	if (!World || !bQuadsOk || ComponentsPerSide < 1 || ComponentsPerSide > 32 || (SectionsPerComponent != 1 && SectionsPerComponent != 2))
	{
		return FString();
	}
	const int32 Size = ComponentsPerSide * SectionsPerComponent * QuadsPerSection + 1;
	// Flat at the middle of the 16-bit range (height 0 at the actor's Z); the push's patch writes the terrain.
	TArray<uint16> Heights;
	Heights.Init(32768, Size * Size);
	TMap<FGuid, TArray<uint16>> HeightData;
	HeightData.Add(FGuid(), MoveTemp(Heights));
	TMap<FGuid, TArray<FLandscapeImportLayerInfo>> PaintData;
	PaintData.Add(FGuid(), TArray<FLandscapeImportLayerInfo>());

	ALandscape* Land = World->SpawnActor<ALandscape>(FVector::ZeroVector, FRotator::ZeroRotator);
	if (!Land)
	{
		return FString();
	}
	Land->SetActorRelativeScale3D(FVector(100.0, 100.0, 100.0));
	Land->StaticLightingLOD = FMath::DivideAndRoundUp(FMath::CeilLogTwo((Size * Size) / (2048 * 2048) + 1), (uint32)2);
	Land->Import(FGuid::NewGuid(), 0, 0, Size - 1, Size - 1, SectionsPerComponent, QuadsPerSection, HeightData, nullptr, PaintData,
		ELandscapeImportAlphamapType::Additive, TArrayView<const FLandscapeLayer>());
	if (ULandscapeInfo* Info = Land->GetLandscapeInfo())
	{
		Info->UpdateLayerInfoMap(Land);
	}
	FActorLabelUtilities::SetActorLabelUnique(Land, TEXT("Landscape"));
	return Land->GetName();
}

UTirSetup* UTirBridgeLibrary::GetSetup(bool bCreate)
{
	if (!bCreate)
	{
		return UTirSetup::FindProject();
	}
	TirBridge::FRunLog Log;
	return UTirSetup::EnsureProject(true, Log);
}

bool UTirBridgeLibrary::SetMaterialSlot(const FString& Layer, UMaterialInterface* Material, bool bGuess)
{
	if (!TirBridge::LayerNameOk(Layer))
	{
		return false;
	}
	TirBridge::FRunLog Log;
	UTirSetup* Setup = UTirSetup::EnsureProject(true, Log);
	if (!Setup)
	{
		return false;
	}
	Setup->Modify();
	FTirMaterialSlot& Slot = Setup->Materials.FindOrAdd(Layer);
	Slot.Material = Material;
	Slot.bGuess = bGuess;
	Slot.bDecided = !bGuess;
	Setup->MarkPackageDirty();
	TirBridge::SaveTirAsset(Setup, true, Log);
	return true;
}

UMaterialInterface* UTirBridgeLibrary::ResolveMaterialSlot(AActor* Landscape, const FString& Layer, bool& bGuess)
{
	const FTirMaterialSlot Slot = UTirSetup::ResolveMaterial(Landscape, Layer);
	bGuess = Slot.bGuess;
	return Slot.IsSet() ? Slot.Material.LoadSynchronous() : nullptr;
}

bool UTirBridgeLibrary::IsWatching()
{
	return FTirBridgeModule::IsLoaded() && FTirBridgeModule::Get().Watcher().IsWatching();
}

FString UTirBridgeLibrary::FoliageStatus()
{
	TSharedRef<FJsonObject> Out = MakeShared<FJsonObject>();
	TSharedRef<FJsonObject> Layers = MakeShared<FJsonObject>();
	if (UWorld* World = TirBridge::EditorWorld())
	{
		for (TActorIterator<AActor> It(World); It; ++It)
		{
			if (!It->Tags.ContainsByPredicate([](const FName& T) { return T.ToString().StartsWith(TEXT("TirFoliageLayer:")); }))
			{
				continue;
			}
			int64 Instances = 0;
			int32 Components = 0;
			int32 Skinned = 0;
			TSharedRef<FJsonObject> Meshes = MakeShared<FJsonObject>();
			auto Count = [&](const UObject* Mesh, int32 N)
			{
				const FString Key = Mesh ? Mesh->GetPathName() : FString(TEXT("none"));
				double Have = 0;
				Meshes->TryGetNumberField(Key, Have);
				Meshes->SetNumberField(Key, Have + N);
				Instances += N;
				++Components;
			};
			for (const UActorComponent* Comp : It->GetComponents())
			{
				if (const UInstancedStaticMeshComponent* Ism = Cast<UInstancedStaticMeshComponent>(Comp))
				{
					Count(Ism->GetStaticMesh(), Ism->GetInstanceCount());
				}
				else if (const UInstancedSkinnedMeshComponent* Iskm = Cast<UInstancedSkinnedMeshComponent>(Comp))
				{
					Count(Iskm->GetSkinnedAsset(), Iskm->GetInstanceCount());
					++Skinned;
				}
			}
			TSharedRef<FJsonObject> L = MakeShared<FJsonObject>();
			L->SetNumberField(TEXT("instances"), static_cast<double>(Instances));
			L->SetNumberField(TEXT("components"), Components);
			L->SetNumberField(TEXT("skinned"), Skinned);
			L->SetObjectField(TEXT("meshes"), Meshes);
			Layers->SetObjectField(It->GetActorLabel(), L);
		}
	}
	Out->SetObjectField(TEXT("layers"), Layers);
	return ToText(Out);
}

TArray<FTransform> UTirBridgeLibrary::FoliageInstanceTransforms(UPrimitiveComponent* Component)
{
	TArray<FTransform> Out;
	if (const UInstancedStaticMeshComponent* Ism = Cast<UInstancedStaticMeshComponent>(Component))
	{
		Out.SetNum(Ism->GetInstanceCount());
		for (int32 I = 0; I < Out.Num(); ++I)
		{
			Ism->GetInstanceTransform(I, Out[I], true);
		}
	}
	else if (const UInstancedSkinnedMeshComponent* Iskm = Cast<UInstancedSkinnedMeshComponent>(Component))
	{
		for (const FSkinnedMeshInstanceData& Instance : Iskm->GetInstanceData())
		{
			Out.Add(FTransform(Instance.Transform) * Iskm->GetComponentTransform());
		}
	}
	return Out;
}

int32 UTirBridgeLibrary::RebuildFoliage()
{
	TirBridge::FRunLog Log;
	return FTirInstancedFoliageImporter::RebuildAll(Log).Layers.Num();
}
FString UTirBridgeLibrary::PullNow()
{
	return ToText(FTirBridgeModule::Get().Watcher().PullNow());
}

void UTirBridgeLibrary::SetUsePythonBridge(bool bUsePython)
{
	FTirBridgeModule::Get().Watcher().SetUsePythonBridge(bUsePython);
}

bool UTirBridgeLibrary::UsesPythonBridge()
{
	return FTirBridgeModule::Get().Watcher().UsesPythonBridge();
}

FString UTirBridgeLibrary::SplineT3dText(const FString& Name)
{
	return TirBridge::SplineT3dText(Name);
}

FString UTirBridgeLibrary::SearchSetupFolders()
{
	TirBridge::FRunLog Log;
	TSharedRef<FJsonObject> Out = MakeShared<FJsonObject>();
	TArray<FString> Changed;
	if (UTirSetup* Setup = UTirSetup::EnsureProject(true, Log))
	{
		Changed = Setup->SearchFolderGuesses(Log);
		UTirSetup::SaveSetup(Setup, Log);
	}
	Out->SetArrayField(TEXT("changed"), TirBridge::StringArray(Changed));
	Out->SetArrayField(TEXT("log"), TirBridge::StringArray(Log.Lines));
	return ToText(Out);
}

FString UTirBridgeLibrary::CheckProjectSettings()
{
	const FTirProjectSettingsStatus S = FTirProjectSettingsStatus::Check();
	const UTirSetup* Setup = UTirSetup::FindProject();
	TSharedRef<FJsonObject> Out = MakeShared<FJsonObject>();
	Out->SetBoolField(TEXT("ok"), S.IsOk());
	Out->SetBoolField(TEXT("needed"), Setup && Setup->HasSkinnedAsset());
	Out->SetBoolField(TEXT("nanite_foliage"), S.bNaniteFoliage);
	Out->SetBoolField(TEXT("dx12"), S.bDx12);
	Out->SetBoolField(TEXT("dx12_by_default"), S.bDx12ByDefault);
	Out->SetBoolField(TEXT("sm6"), S.bSm6);
	Out->SetBoolField(TEXT("nanite_foliage_running"), S.bNaniteFoliageRunning);
	Out->SetStringField(TEXT("file"), S.File);
	return ToText(Out);
}

FString UTirBridgeLibrary::FixProjectSettings()
{
	TArray<FString> Changed;
	FString Error;
	const bool bOk = FTirProjectSettingsStatus::Fix(Changed, Error);
	TSharedRef<FJsonObject> Out = MakeShared<FJsonObject>();
	Out->SetBoolField(TEXT("ok"), bOk);
	Out->SetArrayField(TEXT("changed"), TirBridge::StringArray(Changed));
	Out->SetBoolField(TEXT("restart"), !Changed.IsEmpty());
	Out->SetStringField(TEXT("error"), Error);
	return ToText(Out);
}

FString UTirBridgeLibrary::ApplyToLevel()
{
	TirBridge::FRunLog Log;
	const FTirApplyResult R = TirBridge::ApplyToLevel(Log);
	TSharedRef<FJsonObject> Out = MakeShared<FJsonObject>();
	Out->SetBoolField(TEXT("ok"), R.bOk);
	Out->SetArrayField(TEXT("landscapes"), TirBridge::StringArray(R.Landscapes));
	Out->SetArrayField(TEXT("foliage"), TirBridge::StringArray(R.FoliageLayers));
	Out->SetArrayField(TEXT("foliage_empty"), TirBridge::StringArray(R.FoliageEmpty));
	Out->SetArrayField(TEXT("warnings"), TirBridge::StringArray(R.Warnings));
	Out->SetStringField(TEXT("message"), R.Message);
	return ToText(Out);
}

FString UTirBridgeLibrary::UseSeparateSetup(AActor* Landscape)
{
	TirBridge::FRunLog Log;
	FString Error;
	ALandscape* Land = Cast<ALandscape>(Landscape);
	const FString Path = TirBridge::UseSeparateSetup(Land ? Land : TirBridge::ChosenLandscape(), Log, Error);
	if (!Error.IsEmpty())
	{
		Log.Add(TEXT("WARNING: ") + Error);
	}
	return Path;
}

FString UTirBridgeLibrary::UseSetupChoices(AActor* Landscape, const FString& ChoicesJson)
{
	TArray<TSharedPtr<FJsonValue>> Items;
	const TSharedRef<TJsonReader<>> Reader = TJsonReaderFactory<>::Create(ChoicesJson);
	if (!FJsonSerializer::Deserialize(Reader, Items))
	{
		return FString();
	}
	TArray<FTirSetupAsk> Asks;
	for (const TSharedPtr<FJsonValue>& V : Items)
	{
		const TSharedPtr<FJsonObject>* O = nullptr;
		if (!V.IsValid() || !V->TryGetObject(O))
		{
			return FString();
		}
		FTirSetupAsk A;
		(*O)->TryGetStringField(TEXT("layer"), A.Layer);
		(*O)->TryGetBoolField(TEXT("material"), A.bMaterial);
		(*O)->TryGetStringField(TEXT("kind"), A.Kind);
		(*O)->TryGetBoolField(TEXT("leave_empty"), A.bLeaveEmpty);
		const TArray<TSharedPtr<FJsonValue>>* Choices = nullptr;
		if ((*O)->TryGetArrayField(TEXT("choices"), Choices))
		{
			for (const TSharedPtr<FJsonValue>& C : *Choices)
			{
				A.Choices.Add(FSoftObjectPath(C->AsString()));
			}
		}
		if (A.bMaterial ? !TirBridge::LayerNameOk(A.Layer) : A.Layer.TrimStartAndEnd().IsEmpty())
		{
			return FString();
		}
		if (!A.bMaterial && A.Kind.IsEmpty())
		{
			A.Kind = TEXT("custom");
		}
		Asks.Add(MoveTemp(A));
	}
	TirBridge::FRunLog Log;
	ALandscape* Land = Cast<ALandscape>(Landscape);
	const FTirApplyResult R = TirBridge::UseChoices(Land ? Land : TirBridge::ChosenLandscape(), Asks, Log);
	TSharedRef<FJsonObject> Out = MakeShared<FJsonObject>();
	Out->SetBoolField(TEXT("ok"), R.bOk);
	Out->SetArrayField(TEXT("skipped"), TirBridge::StringArray(R.Skipped));
	Out->SetArrayField(TEXT("landscapes"), TirBridge::StringArray(R.Landscapes));
	Out->SetArrayField(TEXT("foliage"), TirBridge::StringArray(R.FoliageLayers));
	Out->SetArrayField(TEXT("foliage_empty"), TirBridge::StringArray(R.FoliageEmpty));
	Out->SetArrayField(TEXT("warnings"), TirBridge::StringArray(R.Warnings));
	Out->SetStringField(TEXT("message"), R.Message);
	Out->SetArrayField(TEXT("log"), TirBridge::StringArray(Log.Lines));
	return ToText(Out);
}
