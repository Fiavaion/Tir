// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirFoliageImporter.h"

static_assert(sizeof(float) * 5 + sizeof(uint32) == 24, "instances.bin records are 24 bytes");

FTirFoliageResult FTirPcgFoliageImporter::Import(const FTirFoliageRequest& Request)
{
	FTirFoliageResult Result;
	Result.Warnings.Add(TEXT("foliage is not imported yet (planned: Tir's instances.bin as PCG points, one template graph per layer)"));
	return Result;
}
