// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirFoliageImporter.h"

#include "AssetRegistry/AssetRegistryModule.h"
#include "Components/InstancedSkinnedMeshComponent.h"
#include "Components/InstancedStaticMeshComponent.h"
#include "EditorAssetLibrary.h"
#include "Editor.h"
#include "Engine/CollisionProfile.h"
#include "Engine/SkeletalMesh.h"
#include "Engine/SkinnedAsset.h"
#include "Engine/StaticMesh.h"
#include "Engine/Texture2D.h"
#include "EngineUtils.h"
#include "Landscape.h"
#include "Misc/Crc.h"
#include "Misc/FileHelper.h"
#include "Misc/Paths.h"
#include "Subsystems/EditorActorSubsystem.h"
#include "TirBridgeProtocol.h"
#include "TirEditorUtil.h"
#include "TirSetup.h"
#include "UObject/Package.h"

using namespace TirBridge;

namespace
{
	const TCHAR* FoliageDir = TEXT("/Game/Tir/Foliage");
	const TCHAR* PointsDir = TEXT("/Game/Tir/Foliage/Points");
	/**
	 * The tag on a layer's actor: TirFoliageLayer:<landscape key>/<layer slug> (LandscapeKey). Pushes before the key
	 * tagged TirFoliageLayer:<layer slug>; such actors go on the next push of their landscape.
	 */
	const TCHAR* LayerTag = TEXT("TirFoliageLayer:");
	/** The tag on the PCG volumes of pushes before the instanced placement; such actors are removed. */
	const TCHAR* LegacyTag = TEXT("TirFoliage:");
	const TCHAR* OutlinerFolder = TEXT("Tir/Foliage");
	constexpr int64 MaxInstances = 50'000'000;
	constexpr int32 FloatsPerRecord = 5;

	/** An asset-name-safe form of a layer name: ASCII letters and digits, everything else "_". */
	FString Slug(const FString& Name)
	{
		FString Out;
		for (TCHAR C : Name)
		{
			const bool bOk = (C >= '0' && C <= '9') || (C >= 'a' && C <= 'z') || (C >= 'A' && C <= 'Z');
			Out.AppendChar(bOk ? C : TEXT('_'));
		}
		while (Out.Contains(TEXT("__")))
		{
			Out.ReplaceInline(TEXT("__"), TEXT("_"));
		}
		Out.TrimCharInline(TEXT('_'), nullptr);
		return Out.IsEmpty() ? FString(TEXT("Layer")) : Out.Left(48);
	}

	/**
	 * A Tír layer actor's landscape key ("" for an actor of an older push, tagged by layer alone) and layer slug, from
	 * its TirFoliageLayer: tag. False for an actor that is not a Tír layer.
	 */
	bool LayerTagOf(const AActor* Actor, FString& OutKey, FString& OutSlug)
	{
		for (const FName& Tag : Actor->Tags)
		{
			const FString T = Tag.ToString();
			if (T.StartsWith(LayerTag, ESearchCase::CaseSensitive))
			{
				const FString Rest = T.RightChop(FCString::Strlen(LayerTag));
				if (!Rest.Split(TEXT("/"), &OutKey, &OutSlug))
				{
					OutKey.Reset();
					OutSlug = Rest;
				}
				return !OutSlug.IsEmpty();
			}
		}
		return false;
	}

	/** The level's landscapes by LandscapeKey. */
	TMap<FString, ALandscape*> LandscapesByKey()
	{
		TMap<FString, ALandscape*> Out;
		UWorld* World = EditorWorld();
		for (TActorIterator<ALandscape> It(World); World && It; ++It)
		{
			Out.Add(LandscapeKey(*It), *It);
		}
		return Out;
	}

	bool IsLegacyVolume(const AActor* Actor)
	{
		return Actor->Tags.ContainsByPredicate([](const FName& T) { return T.ToString().StartsWith(LegacyTag, ESearchCase::CaseSensitive); });
	}

	/** /Game/Tir/Foliage/Points/TirPoints_<landscape key>_<layer slug>. */
	FString PointsPath(const FString& Key, const FString& LayerSlug)
	{
		return FString::Printf(TEXT("%s/TirPoints_%s_%s"), PointsDir, *Key, *LayerSlug);
	}

	// ----------------------------------------------------------------------------------- per-instance hash

	/** SplitMix64's finaliser. */
	uint64 Mix(uint64 Z)
	{
		Z += 0x9E3779B97F4A7C15ull;
		Z = (Z ^ (Z >> 30)) * 0xBF58476D1CE4E5B9ull;
		Z = (Z ^ (Z >> 27)) * 0x94D049BB133111EBull;
		return Z ^ (Z >> 31);
	}

	/** An instance's hash: its world position in Tír (to the millimetre) and its layer name; never its index. */
	uint64 InstanceHash(uint32 LayerHash, float XM, float YM)
	{
		const uint64 Qx = static_cast<uint64>(FMath::RoundToInt64(static_cast<double>(XM) * 1000.0));
		const uint64 Qy = static_cast<uint64>(FMath::RoundToInt64(static_cast<double>(YM) * 1000.0));
		return Mix(Mix(Mix(LayerHash) ^ Qx) ^ Qy);
	}

	/** A number in [0, 1) from an instance's hash, one stream per `Salt` (mesh, size, tilt amount, tilt direction). */
	double Unit(uint64 Hash, uint64 Salt)
	{
		return static_cast<double>(Mix(Hash ^ Mix(Salt)) >> 11) * (1.0 / 9007199254740992.0);
	}

	// ----------------------------------------------------------------------------------- placement

	/** One mesh of a slot, loaded. */
	struct FMeshChoice
	{
		UStaticMesh* Static = nullptr;
		USkinnedAsset* Skinned = nullptr;
		int32 Weight = 1;
		/** The mesh's own bounds, cm. */
		FBox Box = FBox(ForceInit);
		TArray<FTransform> Transforms;
	};

	/** The slot's meshes that load as a static mesh or a skinned asset; a mesh that does not is a warning. */
	TArray<FMeshChoice> LoadMeshes(const FTirFoliageSlot& Slot, const FString& LayerName, TArray<FString>& Warnings)
	{
		TArray<FMeshChoice> Out;
		for (const FTirFoliageMesh& M : Slot.Meshes)
		{
			if (M.Mesh.IsNull())
			{
				continue;
			}
			UObject* Object = M.Mesh.LoadSynchronous();
			FMeshChoice C;
			C.Weight = FMath::Max(1, M.Weight);
			C.Static = Cast<UStaticMesh>(Object);
			C.Skinned = C.Static ? nullptr : Cast<USkinnedAsset>(Object);
			if (C.Static)
			{
				C.Box = C.Static->GetBoundingBox();
			}
			else if (USkeletalMesh* Skeletal = Cast<USkeletalMesh>(C.Skinned))
			{
				C.Box = Skeletal->GetImportedBounds().GetBox();
			}
			else if (C.Skinned)
			{
				C.Box = C.Skinned->GetBounds().GetBox();
			}
			if (!C.Static && !C.Skinned)
			{
				Warnings.Add(FString::Printf(TEXT("foliage layer %s: %s is not a static mesh or skinned asset and was left out"), *LayerName,
					*M.Mesh.ToString()));
				continue;
			}
			Out.Add(MoveTemp(C));
		}
		return Out;
	}

	/** Each of `Meshes` gets the transforms of the layer's instances that picked it, placed as `Slot` says. */
	void PlaceInstances(const UTirFoliagePoints& P, const FTirFoliageSlot& Slot, TArray<FMeshChoice>& Meshes)
	{
		int64 TotalWeight = 0;
		for (const FMeshChoice& C : Meshes)
		{
			TotalWeight += C.Weight;
		}
		const uint32 LayerHash = FCrc::StrCrc32(*P.LayerName);
		const double S = P.UeScale;
		const double Cm = 100.0 * S;
		// Tír's pixel centres sit at (i + 0.5) / n of the span; Unreal lays the height image's texel centres edge to edge
		// (docs/foliage/format.md "Placing instances in Unreal"), the same remap as the drawn-path splines.
		auto LandscapeM = [](double Rel, double Span, double N) { return (Rel / Span * N - 0.5) / (N - 1.0) * Span; };
		// SizeM: one side 0 means that size alone.
		const double SizeLo = Slot.SizeM.X > 0.0 ? Slot.SizeM.X : Slot.SizeM.Y;
		const double SizeHi = Slot.SizeM.Y > 0.0 ? Slot.SizeM.Y : Slot.SizeM.X;
		const bool bSized = SizeHi > 0.0;
		for (FMeshChoice& C : Meshes)
		{
			C.Transforms.Reset();
		}
		for (int32 I = 0; I < P.Count; ++I)
		{
			const float* R = P.Records.GetData() + static_cast<int64>(I) * FloatsPerRecord;
			const uint64 Hash = InstanceHash(LayerHash, R[0], R[1]);
			int64 Pick = static_cast<int64>(Unit(Hash, 1) * static_cast<double>(TotalWeight));
			int32 Which = 0;
			while (Which + 1 < Meshes.Num() && Pick >= Meshes[Which].Weight)
			{
				Pick -= Meshes[Which].Weight;
				++Which;
			}
			FMeshChoice& C = Meshes[Which];
			// Tír's instance scale at this Size in Unreal; a sized slot fits the mesh's largest horizontal extent.
			const double Base = static_cast<double>(R[4]) * S;
			const FVector Extent = C.Box.IsValid ? C.Box.GetSize() : FVector::ZeroVector;
			const double Horizontal = FMath::Max(Extent.X, Extent.Y);
			double K = Base;
			if (bSized && Horizontal > 1e-3)
			{
				K = FMath::Lerp(SizeLo, SizeHi, Unit(Hash, 2)) * 100.0 / Horizontal * Base;
			}
			// A sized slot (rocks) stands the mesh's bounds bottom on the ground, so a rock with its pivot at its centre
			// sits on the ground before it sinks; trees and other unsized meshes stand on their pivot.
			const double Bottom = bSized && C.Box.IsValid ? C.Box.Min.Z * K : 0.0;
			const double Z = static_cast<double>(R[2]) * Cm - Bottom - Slot.SinkM * 100.0 * Base - Slot.SinkFraction * Extent.Z * K;
			const FVector Location(P.CornerCm.X + LandscapeM(R[0] - P.OriginM.X, P.SizeM.X, P.HeightRes.X) * Cm,
				P.CornerCm.Y + LandscapeM(R[1] - P.OriginM.Y, P.SizeM.Y, P.HeightRes.Y) * Cm, Z);
			// Tír's yaw turns +x towards +y; Unreal's yaw turns +X towards +Y, and the landscape maps x to X and y to Y
			// without a flip (row 0, the north edge, is the landscape's -Y edge), so the angle carries over as it is.
			// The lean (pitch and roll, applied before the yaw) leaves the heading unchanged.
			const double Lean = Unit(Hash, 3) * Slot.TiltDeg;
			const double Toward = Unit(Hash, 4) * 2.0 * PI;
			const FRotator Rotation(Lean * FMath::Cos(Toward), R[3], Lean * FMath::Sin(Toward));
			C.Transforms.Emplace(Rotation, Location, FVector(K));
		}
	}

	/**
	 * The actor of a landscape's layer: found by its tag, else spawned at the origin with a static root, in the
	 * Tir/Foliage folder, labelled "TirFoliage <layer> (<landscape label>)".
	 */
	AActor* EnsureLayerActor(const FString& Key, const FString& LayerSlug, const FString& LayerName, const ALandscape* Land, FRunLog& Log)
	{
		UWorld* World = EditorWorld();
		if (!World)
		{
			return nullptr;
		}
		const FName Tag(*FString::Printf(TEXT("%s%s/%s"), LayerTag, *Key, *LayerSlug));
		for (TActorIterator<AActor> It(World); It; ++It)
		{
			if (It->Tags.Contains(Tag))
			{
				return *It;
			}
		}
		AActor* Actor = World->SpawnActor<AActor>(AActor::StaticClass(), FTransform::Identity);
		if (!Actor)
		{
			return nullptr;
		}
		USceneComponent* Root = NewObject<USceneComponent>(Actor, TEXT("Root"), RF_Transactional);
		Root->SetMobility(EComponentMobility::Static);
		Actor->SetRootComponent(Root);
		Actor->AddInstanceComponent(Root);
		Root->RegisterComponent();
		Actor->Tags.Add(Tag);
		Actor->SetActorLabel(FString::Printf(TEXT("TirFoliage %s (%s)"), *LayerName, *Land->GetActorLabel()));
		Actor->SetFolderPath(OutlinerFolder);
		Log.Add(FString::Printf(TEXT("created the foliage actor for layer %s of %s"), *LayerName, *Land->GetActorLabel()));
		return Actor;
	}

	/** Remove the instanced components a layer actor holds (what an earlier push or rebuild placed). */
	void ClearLayerActor(AActor* Actor)
	{
		TArray<UPrimitiveComponent*> Old;
		for (UActorComponent* Comp : Actor->GetComponents())
		{
			if (Cast<UInstancedStaticMeshComponent>(Comp) || Cast<UInstancedSkinnedMeshComponent>(Comp))
			{
				Old.Add(CastChecked<UPrimitiveComponent>(Comp));
			}
		}
		if (Old.IsEmpty())
		{
			return;
		}
		Actor->Modify();
		for (UPrimitiveComponent* Comp : Old)
		{
			Actor->RemoveInstanceComponent(Comp);
			Comp->DestroyComponent();
		}
	}

	/** One instanced component on `Actor` per mesh that got instances; the number of instances placed. */
	int64 AddComponents(AActor* Actor, TArray<FMeshChoice>& Meshes)
	{
		int64 Placed = 0;
		USceneComponent* Root = Actor->GetRootComponent();
		for (FMeshChoice& C : Meshes)
		{
			if (C.Transforms.IsEmpty())
			{
				continue;
			}
			UObject* Asset = C.Static ? static_cast<UObject*>(C.Static) : static_cast<UObject*>(C.Skinned);
			if (C.Static)
			{
				const FName Name = MakeUniqueObjectName(Actor, UInstancedStaticMeshComponent::StaticClass(), *(TEXT("ISM_") + Asset->GetName()));
				UInstancedStaticMeshComponent* Ism = NewObject<UInstancedStaticMeshComponent>(Actor, Name, RF_Transactional);
				Ism->SetMobility(EComponentMobility::Static);
				Ism->SetCollisionProfileName(UCollisionProfile::NoCollision_ProfileName);
				Ism->SetStaticMesh(C.Static);
				Ism->SetupAttachment(Root);
				Actor->AddInstanceComponent(Ism);
				Ism->RegisterComponent();
				Ism->AddInstances(C.Transforms, false, true, false);
			}
			else
			{
				const FName Name = MakeUniqueObjectName(Actor, UInstancedSkinnedMeshComponent::StaticClass(), *(TEXT("ISKM_") + Asset->GetName()));
				UInstancedSkinnedMeshComponent* Iskm = NewObject<UInstancedSkinnedMeshComponent>(Actor, Name, RF_Transactional);
				Iskm->SetCollisionProfileName(UCollisionProfile::NoCollision_ProfileName);
				Iskm->SetSkinnedAsset(C.Skinned);
				Iskm->SetupAttachment(Root);
				Actor->AddInstanceComponent(Iskm);
				Iskm->RegisterComponent();
				TArray<int32> Animations;
				Animations.SetNumZeroed(C.Transforms.Num());
				Iskm->AddInstances(C.Transforms, Animations, false, true);
			}
			Placed += C.Transforms.Num();
		}
		return Placed;
	}

	/**
	 * Place a layer's points on its actor from the current slots: true with the instances placed, false (no meshes left
	 * on the actor) when the slot is empty or only guessed.
	 */
	bool BuildLayer(AActor* Actor, const UTirFoliagePoints& P, const ALandscape* Land, int64& OutPlaced, TArray<FString>& Warnings, FRunLog& Log)
	{
		OutPlaced = 0;
		ClearLayerActor(Actor);
		FTirFoliageSlot Slot;
		const bool bSet = UTirSetup::ResolveFoliage(Land, P.LayerName, P.Kind.IsEmpty() ? FString(TEXT("custom")) : P.Kind, Slot);
		if (bSet && Slot.bDecided && !Slot.bGuess && !Slot.IsSet())
		{
			// Chosen in the set-up: this layer has no meshes (Leave this layer out). Not a problem to warn about.
			Log.Add(FString::Printf(TEXT("foliage layer %s: %d points, left out (chosen in the set-up)"), *P.LayerName, P.Count));
			return false;
		}
		TArray<FMeshChoice> Meshes = bSet && !Slot.bGuess ? LoadMeshes(Slot, P.LayerName, Warnings) : TArray<FMeshChoice>();
		if (Meshes.IsEmpty())
		{
			Warnings.Add(FString::Printf(TEXT("foliage layer %s was left out: no meshes are chosen for it (layer %s or kind %s) in %s%s"), *P.LayerName,
				*P.LayerName, *P.Kind, UTirSetup::ProjectPath, bSet && Slot.bGuess ? TEXT(", only guesses") : TEXT("")));
			Log.Add(FString::Printf(TEXT("foliage layer %s: %d points, left out (no meshes chosen)"), *P.LayerName, P.Count));
			return false;
		}
		PlaceInstances(P, Slot, Meshes);
		OutPlaced = AddComponents(Actor, Meshes);
		Log.Add(FString::Printf(TEXT("foliage layer %s: %lld instance(s) of %d mesh(es)"), *P.LayerName, OutPlaced, Meshes.Num()));
		return true;
	}

	/** The landscape's layer's points asset, created on first use, replaced by this push's instances. */
	UTirFoliagePoints* WritePoints(const FString& Key, const FString& LayerSlug, const FTirFoliageLayer& L, const ALandscape* Land,
		const TArray<const FTirFoliageInstance*>& Mine, const FVector2D& Corner, const double (&Origin)[2], const double (&Size)[2], const double (&Res)[2],
		double S, bool bSave, FRunLog& Log)
	{
		const FString Path = PointsPath(Key, LayerSlug);
		UTirFoliagePoints* P = UEditorAssetLibrary::DoesAssetExist(Path) ? Cast<UTirFoliagePoints>(UEditorAssetLibrary::LoadAsset(Path)) : nullptr;
		if (!P)
		{
			UPackage* Package = CreatePackage(*Path);
			P = NewObject<UTirFoliagePoints>(Package, *FPaths::GetBaseFilename(Path), RF_Public | RF_Standalone | RF_Transactional);
			FAssetRegistryModule::AssetCreated(P);
		}
		P->Modify();
		P->LayerName = L.Name;
		P->Kind = L.Kind.IsEmpty() ? FString(TEXT("custom")) : L.Kind;
		P->Landscape = Land->GetName();
		P->LandscapeKey = Key;
		P->Count = Mine.Num();
		P->Records.SetNumUninitialized(Mine.Num() * FloatsPerRecord);
		for (int32 I = 0; I < Mine.Num(); ++I)
		{
			float* R = P->Records.GetData() + static_cast<int64>(I) * FloatsPerRecord;
			R[0] = Mine[I]->XM;
			R[1] = Mine[I]->YM;
			R[2] = Mine[I]->ZM;
			R[3] = Mine[I]->YawDeg;
			R[4] = Mine[I]->Scale;
		}
		P->CornerCm = Corner;
		P->OriginM = FVector2D(Origin[0], Origin[1]);
		P->SizeM = FVector2D(Size[0], Size[1]);
		P->HeightRes = FVector2D(Res[0], Res[1]);
		P->UeScale = S;
		P->MarkPackageDirty();
		SaveTirAsset(P, bSave, Log);
		return P;
	}

	/** Linear, grayscale, no mips: the density as a PCG texture sampler should read it. T_Density_<landscape key>_<layer>. */
	void ImportDensity(const FString& File, const FString& Key, const FString& LayerSlug, bool bSave, TArray<FString>& Warnings, FRunLog& Log)
	{
		FString Error;
		UTexture2D* Tex = ImportTexture(File, FString(FoliageDir) + TEXT("/Density"), FString::Printf(TEXT("T_Density_%s_%s"), *Key, *LayerSlug), true, Error);
		if (!Tex)
		{
			Warnings.Add(FString::Printf(TEXT("the density map %s was not imported: %s"), *FPaths::GetCleanFilename(File), *Error));
			return;
		}
		Tex->Modify();
		Tex->SRGB = false;
		Tex->CompressionSettings = TC_Grayscale;
		Tex->MipGenSettings = TMGS_NoMipmaps;
		Tex->PostEditChange();
		SaveTirAsset(Tex, bSave, Log);
	}

	void DestroyActors(const TArray<AActor*>& Actors)
	{
		UEditorActorSubsystem* Subsystem = GEditor ? GEditor->GetEditorSubsystem<UEditorActorSubsystem>() : nullptr;
		for (AActor* A : Actors)
		{
			if (Subsystem)
			{
				Subsystem->DestroyActor(A);
			}
		}
	}
}

bool FTirInstancedFoliageImporter::ReadInstances(const FString& Path, TArray<FTirFoliageInstance>& Out, FString& OutError)
{
	TArray<uint8> Bytes;
	if (!FFileHelper::LoadFileToArray(Bytes, *Path))
	{
		OutError = TEXT("instances.bin could not be read");
		return false;
	}
	if (Bytes.Num() < 16 || FMemory::Memcmp(Bytes.GetData(), "TIRFOL01", 8) != 0)
	{
		OutError = TEXT("instances.bin is not a TIRFOL01 file");
		return false;
	}
	uint64 Count = 0;
	FMemory::Memcpy(&Count, Bytes.GetData() + 8, 8);
	if (Count > static_cast<uint64>(MaxInstances) || static_cast<uint64>(Bytes.Num()) != 16 + Count * 24)
	{
		OutError = FString::Printf(TEXT("instances.bin says %llu instances but holds %d bytes"), static_cast<unsigned long long>(Count), Bytes.Num());
		return false;
	}
	Out.SetNum(static_cast<int32>(Count));
	for (int32 I = 0; I < Out.Num(); ++I)
	{
		const uint8* R = Bytes.GetData() + 16 + I * 24;
		FTirFoliageInstance& D = Out[I];
		FMemory::Memcpy(&D.XM, R, 4);
		FMemory::Memcpy(&D.YM, R + 4, 4);
		FMemory::Memcpy(&D.ZM, R + 8, 4);
		FMemory::Memcpy(&D.YawDeg, R + 12, 4);
		FMemory::Memcpy(&D.Scale, R + 16, 4);
		FMemory::Memcpy(&D.Layer, R + 20, 4);
		if (!FMath::IsFinite(D.XM) || !FMath::IsFinite(D.YM) || !FMath::IsFinite(D.ZM) || !FMath::IsFinite(D.YawDeg) || !(D.Scale > 0.f)
			|| !FMath::IsFinite(D.Scale))
		{
			OutError = FString::Printf(TEXT("instances.bin record %d is not a valid instance"), I);
			return false;
		}
	}
	return true;
}

static bool NumberAt(const TSharedPtr<FJsonObject>& O, const TCHAR* Field, int32 Index, double& Out)
{
	const TArray<TSharedPtr<FJsonValue>>* A = nullptr;
	if (!O.IsValid() || !O->TryGetArrayField(Field, A) || !A->IsValidIndex(Index) || (*A)[Index]->Type != EJson::Number)
	{
		return false;
	}
	Out = (*A)[Index]->AsNumber();
	return FMath::IsFinite(Out);
}

FTirFoliageResult FTirInstancedFoliageImporter::Import(const FTirFoliageRequest& Request, FRunLog& Log)
{
	FTirFoliageResult Result;
	auto Fail = [&Result, &Log](const FString& Why)
	{
		Result.Warnings.Add(TEXT("foliage was not placed: ") + Why);
		Log.Add(TEXT("WARNING: foliage was not placed: ") + Why);
		return Result;
	};
	const TSharedPtr<FJsonObject>& M = Request.Manifest;
	double Version = 0;
	if (!M.IsValid() || !M->TryGetNumberField(TEXT("format_version"), Version) || Version != FormatVersion)
	{
		return Fail(FString::Printf(TEXT("foliage.json format_version %s is not %d; update the plugin"), *PyG(Version), FormatVersion));
	}
	const TSharedPtr<FJsonObject>* Extent = nullptr;
	double Origin[2], Size[2], Res[2];
	if (!M->TryGetObjectField(TEXT("extent"), Extent) || !NumberAt(*Extent, TEXT("origin_m"), 0, Origin[0]) || !NumberAt(*Extent, TEXT("origin_m"), 1, Origin[1])
		|| !NumberAt(*Extent, TEXT("size_m"), 0, Size[0]) || !NumberAt(*Extent, TEXT("size_m"), 1, Size[1]) || !NumberAt(M, TEXT("height_res"), 0, Res[0])
		|| !NumberAt(M, TEXT("height_res"), 1, Res[1]) || Size[0] <= 0 || Size[1] <= 0 || Res[0] < 2 || Res[1] < 2)
	{
		return Fail(TEXT("foliage.json has no usable extent or height_res"));
	}
	double S = 1.0;
	const TSharedPtr<FJsonObject>* Ue = nullptr;
	if (M->TryGetObjectField(TEXT("ue"), Ue))
	{
		(*Ue)->TryGetNumberField(TEXT("scale"), S);
	}
	if (!(S >= MinScale && S <= MaxScale))
	{
		return Fail(FString::Printf(TEXT("ue.scale = %s is out of range"), *PyG(S)));
	}
	TArray<FTirFoliageLayer> Layers;
	const TArray<TSharedPtr<FJsonValue>>* LayerValues = nullptr;
	if (M->TryGetArrayField(TEXT("layers"), LayerValues))
	{
		for (const TSharedPtr<FJsonValue>& V : *LayerValues)
		{
			const TSharedPtr<FJsonObject>* LO = nullptr;
			if (!V->TryGetObject(LO))
			{
				continue;
			}
			FTirFoliageLayer L;
			double Index = -1;
			(*LO)->TryGetNumberField(TEXT("index"), Index);
			L.Index = static_cast<int32>(Index);
			(*LO)->TryGetStringField(TEXT("name"), L.Name);
			(*LO)->TryGetStringField(TEXT("kind"), L.Kind);
			(*LO)->TryGetStringField(TEXT("map"), L.Map);
			double Count = 0;
			(*LO)->TryGetNumberField(TEXT("instance_count"), Count);
			L.InstanceCount = static_cast<int64>(Count);
			if (L.Index >= 0 && L.Index < 64)
			{
				Layers.Add(L);
			}
		}
	}
	if (Layers.IsEmpty())
	{
		return Fail(TEXT("foliage.json lists no layers"));
	}
	FString InstancesRel = TEXT("instances.bin");
	const TSharedPtr<FJsonObject>* InstancesInfo = nullptr;
	if (M->TryGetObjectField(TEXT("instances"), InstancesInfo))
	{
		(*InstancesInfo)->TryGetStringField(TEXT("file"), InstancesRel);
	}
	FString InstancesPath, Error;
	if (!ResolveInside(Request.BundleFolder, InstancesRel, InstancesPath, Error))
	{
		return Fail(Error);
	}
	TArray<FTirFoliageInstance> Instances;
	if (!ReadInstances(InstancesPath, Instances, Error))
	{
		return Fail(Error);
	}
	UWorld* World = EditorWorld();
	if (!World)
	{
		return Fail(TEXT("there is no editor level"));
	}
	ALandscape* Land = Request.Landscape;
	if (!Land)
	{
		return Fail(TEXT("there is no landscape for it"));
	}
	const FVector2D Corner = TerrainCorner(Land);
	// Everything of this push is this landscape's: two landscapes (here or in another level) keep their own.
	const FString Key = LandscapeKey(Land);
	// The project's set-up exists from the first foliage push on, so the meshes can be chosen there.
	UTirSetup::EnsureProject(Request.bSaveAssets, Log);

	TMap<uint32, TArray<const FTirFoliageInstance*>> ByLayer;
	for (const FTirFoliageInstance& D : Instances)
	{
		ByLayer.FindOrAdd(D.Layer).Add(&D);
	}
	TSet<FString> Placed;
	for (const FTirFoliageLayer& L : Layers)
	{
		const FString LayerSlug = Slug(L.Name);
		if (Placed.Contains(LayerSlug))
		{
			Result.Warnings.Add(FString::Printf(TEXT("foliage layer %s has the same asset name as another layer and was left out"), *L.Name));
			continue;
		}
		Placed.Add(LayerSlug);
		FString MapPath, MapError;
		if (!L.Map.IsEmpty() && ResolveInside(Request.BundleFolder, L.Map, MapPath, MapError))
		{
			ImportDensity(MapPath, Key, LayerSlug, Request.bSaveAssets, Result.Warnings, Log);
		}
		else if (!L.Map.IsEmpty())
		{
			Result.Warnings.Add(MapError);
		}
		Result.Kinds.Add(L.Name, L.Kind.IsEmpty() ? FString(TEXT("custom")) : L.Kind);
		static const TArray<const FTirFoliageInstance*> None;
		const TArray<const FTirFoliageInstance*>* Mine = ByLayer.Find(static_cast<uint32>(L.Index));
		UTirFoliagePoints* Points = WritePoints(Key, LayerSlug, L, Land, Mine ? *Mine : None, Corner, Origin, Size, Res, S, Request.bSaveAssets, Log);
		AActor* Actor = EnsureLayerActor(Key, LayerSlug, L.Name, Land, Log);
		if (!Actor)
		{
			Result.Warnings.Add(FString::Printf(TEXT("foliage layer %s: its actor could not be made"), *L.Name));
			continue;
		}
		int64 Count = 0;
		if (BuildLayer(Actor, *Points, Land, Count, Result.Warnings, Log))
		{
			Result.Layers.Add(L.Name);
			Result.Instances += Count;
		}
		else
		{
			Result.EmptyLayers.Add(L.Name);
		}
	}
	// This landscape's layers the push no longer has lose their actors (the points assets stay). Other landscapes'
	// actors are left alone, except those whose landscape is no longer in the level (its path changed, as with Save
	// As: they can never be rebuilt, and would double the new ones). The PCG volumes of older pushes go, and so do
	// the actors and points of pushes before the landscape key that were this landscape's.
	const TMap<FString, ALandscape*> Lands = LandscapesByKey();
	TArray<AActor*> Stale;
	for (TActorIterator<AActor> It(World); It; ++It)
	{
		FString ActorKey, LayerSlug;
		if (IsLegacyVolume(*It))
		{
			Stale.Add(*It);
		}
		else if (LayerTagOf(*It, ActorKey, LayerSlug))
		{
			if (ActorKey.IsEmpty())
			{
				// Before the key: TirPoints_<layer> names the landscape it was pushed to by actor name.
				const FString OldPath = FString::Printf(TEXT("%s/TirPoints_%s"), PointsDir, *LayerSlug);
				const UTirFoliagePoints* Old =
					UEditorAssetLibrary::DoesAssetExist(OldPath) ? Cast<UTirFoliagePoints>(UEditorAssetLibrary::LoadAsset(OldPath)) : nullptr;
				if (!Old || Old->Landscape == Land->GetName() || Lands.Num() == 1)
				{
					Stale.Add(*It);
				}
			}
			else if ((ActorKey == Key && !Placed.Contains(LayerSlug)) || !Lands.Contains(ActorKey))
			{
				Stale.Add(*It);
			}
		}
	}
	if (!Stale.IsEmpty())
	{
		DestroyActors(Stale);
		Log.Add(FString::Printf(TEXT("removed %d foliage actor(s) of layers this push does not have, of a landscape no longer in the level, or of an older push"),
			Stale.Num()));
	}
	// Points with a landscape key are known from the Asset Registry without loading them (they can be large).
	TArray<FString> OldPoints;
	TArray<FAssetData> PointAssets;
	IAssetRegistry::GetChecked().GetAssetsByPath(FName(PointsDir), PointAssets, false);
	for (const FAssetData& A : PointAssets)
	{
		FString HasKey;
		if (A.GetTagValue(GET_MEMBER_NAME_CHECKED(UTirFoliagePoints, LandscapeKey), HasKey) && !HasKey.IsEmpty())
		{
			continue;
		}
		const UTirFoliagePoints* P = Cast<UTirFoliagePoints>(A.GetAsset());
		if (P && P->LandscapeKey.IsEmpty() && P->Landscape == Land->GetName())
		{
			OldPoints.Add(A.PackageName.ToString());
		}
	}
	for (const FString& Path : OldPoints)
	{
		Log.Add(UEditorAssetLibrary::DeleteAsset(Path)
			? FString::Printf(TEXT("removed %s (points of an older push, before the landscape key)"), *Path)
			: FString::Printf(TEXT("could not remove %s (points of an older push); delete it by hand"), *Path));
	}
	Result.bOk = true;
	return Result;
}

FTirFoliageResult FTirInstancedFoliageImporter::RebuildAll(FRunLog& Log)
{
	FTirFoliageResult Result;
	UWorld* World = EditorWorld();
	if (!World)
	{
		return Result;
	}
	// Only this level's landscapes' layers, each from its own landscape's points.
	const TMap<FString, ALandscape*> Lands = LandscapesByKey();
	TArray<AActor*> Actors;
	for (TActorIterator<AActor> It(World); It; ++It)
	{
		FString ActorKey, LayerSlug;
		if (LayerTagOf(*It, ActorKey, LayerSlug))
		{
			Actors.Add(*It);
		}
	}
	for (AActor* Actor : Actors)
	{
		FString ActorKey, LayerSlug;
		LayerTagOf(Actor, ActorKey, LayerSlug);
		ALandscape* const* Land = Lands.Find(ActorKey);
		if (ActorKey.IsEmpty() || !Land)
		{
			Result.Warnings.Add(FString::Printf(TEXT("%s was left as it is (%s); push from Tir again"), *Actor->GetActorLabel(),
				ActorKey.IsEmpty() ? TEXT("it is from an older push") : TEXT("its landscape is not in this level")));
			continue;
		}
		const FString Path = PointsPath(ActorKey, LayerSlug);
		const UTirFoliagePoints* P = UEditorAssetLibrary::DoesAssetExist(Path) ? Cast<UTirFoliagePoints>(UEditorAssetLibrary::LoadAsset(Path)) : nullptr;
		if (!P || P->Records.Num() != P->Count * FloatsPerRecord)
		{
			Result.Warnings.Add(FString::Printf(TEXT("%s has no usable points at %s; push from Tír again"), *Actor->GetActorLabel(), *Path));
			continue;
		}
		Result.Kinds.Add(P->LayerName, P->Kind);
		int64 Count = 0;
		if (BuildLayer(Actor, *P, *Land, Count, Result.Warnings, Log))
		{
			Result.Layers.Add(P->LayerName);
			Result.Instances += Count;
		}
		else
		{
			Result.EmptyLayers.Add(P->LayerName);
		}
	}
	for (const FString& W : Result.Warnings)
	{
		Log.Add(TEXT("WARNING: ") + W);
	}
	Log.Add(FString::Printf(TEXT("rebuilt %d foliage layer(s) from %s (%d left out)"), Result.Layers.Num(), UTirSetup::ProjectPath, Result.EmptyLayers.Num()));
	Result.bOk = true;
	return Result;
}
